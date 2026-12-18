//! Flags: components of one `bool` that systems and `#[per_atom]` functions only ever raise.
//!
//! A flag is made with `#[gpu_component(flag)]`. Kernels on the GPU can set a value, but cannot add a component, so a
//! kernel that wants to mark an atom raises a flag instead. [FlagComponentPairing] then adds the marker component to
//! each atom whose flag is raised. The GPU backend reads a flag back by listing the atoms whose flag is raised, which
//! costs little when there are few, rather than copying the flag of every atom.
//!
//! ```
//! use atomecs::flag::FlagComponentPairing;
//! use atomecs::gpu_component;
//! use bevy::prelude::*;
//!
//! #[gpu_component(flag)]
//! #[derive(Component, Clone, Copy, Default)]
//! struct TooHot(bool);
//!
//! #[derive(Component, Default)]
//! struct Glowing;
//!
//! let mut app = App::new();
//! app.add_plugins(FlagComponentPairing::<Glowing, TooHot>::default());
//! let atom = app.world_mut().spawn(TooHot(true)).id();
//! app.update();
//! assert!(app.world().entity(atom).contains::<Glowing>());
//! ```

use crate::gpu_data::{Flag, GpuData};
use crate::schedule::{configure_simulation_sets, SimulationSet};
use bevy::prelude::*;
use std::marker::PhantomData;

/// Adds `Marker` to atoms whose flag `F` is raised, early in [SimulationSet::Cleanup]. Order systems that use the
/// marker after [mark_raised_flags]`::<Marker, F>`.
pub struct FlagComponentPairing<Marker, F> {
    marker: PhantomData<fn() -> (Marker, F)>,
}

impl<Marker, F> Default for FlagComponentPairing<Marker, F> {
    fn default() -> Self {
        Self {
            marker: PhantomData,
        }
    }
}

impl<Marker, F> Plugin for FlagComponentPairing<Marker, F>
where
    Marker: Component + Default,
    F: Component + Flag + GpuData,
{
    fn build(&self, app: &mut App) {
        configure_simulation_sets(app);
        app.add_systems(
            Update,
            mark_raised_flags::<Marker, F>.in_set(SimulationSet::Cleanup),
        );
    }
}

/// Adds `Marker` to entities whose flag `F` is raised.
pub fn mark_raised_flags<Marker: Component + Default, F: Component + Flag>(
    flags: Query<(Entity, &F), (Changed<F>, Without<Marker>)>,
    mut commands: Commands,
) {
    for (entity, flag) in flags.iter() {
        if flag.is_raised() {
            commands.entity(entity).insert(Marker::default());
        }
    }
}
