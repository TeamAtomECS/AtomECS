//! A module that implements systems and components for dipole trapping in AtomECS.

use crate::gravity::apply_gravitational_forces;
use crate::laser::index::LaserIndex;
use crate::magnetic::force::apply_magnetic_forces;
use crate::schedule::{configure_simulation_sets, SimulationSet};
pub use atomecs_kernels::dipole::*;
use bevy::prelude::*;

use force::apply_dipole_force_system;

/// A system that attaches `DipoleLightIndex` components to entities which have `DipoleLight` but no index.

pub fn attach_index_to_dipole_light_system(
    mut commands: Commands,
    query: Query<(Entity, &DipoleLight), Without<LaserIndex>>,
) {
    for (entity, _) in query.iter() {
        commands.entity(entity).insert(LaserIndex::default());
    }
}

/// This plugin implements a dipole force that can be used to confine cold atoms.
/// 
/// See also [crate::dipole]
/// 
/// # Generic Arguments
/// 
/// * `N`: The maximum number of laser beams (must match the `LaserPlugin`).
pub struct DipolePlugin<const N : usize>;
impl<const N: usize> Plugin for DipolePlugin<N> {
    fn build(&self, app: &mut App) {
        configure_simulation_sets(app);
        app
            .add_systems(Update, apply_dipole_force_system::<N>
                .in_set(SimulationSet::Forces)
                // Add forces in a fixed order, so that rounding is reproducible.
                .after(apply_gravitational_forces)
                .after(apply_magnetic_forces));
        app
            .add_systems(Update, 
                attach_index_to_dipole_light_system
                .in_set(SimulationSet::Initialise)); 
    }
}