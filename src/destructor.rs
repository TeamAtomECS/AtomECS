//! Systems and Components used to delete atoms from the simulation.
//!
//! Removing atoms that will not be of interest for further simulation (eg, those that escape the trapping region)
//! ensures that time will not be wasted simulating them.
//!
//! To remove an atom, raise its [RemovalRequested] flag, from a `#[per_atom]` function or any system. This works on
//! both the CPU and the GPU. On the CPU, [DestroyAtomsPlugin] then marks the atom [ToBeDestroyed] early in
//! [SimulationSet::Cleanup], and removes it. A CPU system that already uses `Commands` may insert [ToBeDestroyed]
//! directly instead; it has the same effect.
//!
//! On the GPU, an atom whose flag a kernel raises is left out of every later kernel at once, but its entity is
//! despawned later, so that the CPU need not wait for the GPU in every step: before the next CPU system that looks at
//! atoms, at [sync](crate::gpu::sync), and every few steps, as `GpuSyncConfiguration` says, so that new atoms can take
//! its entity. No system that looks at atoms sees it. The flag is never raised on the CPU, and the atom is not marked
//! [ToBeDestroyed].

use crate::atom::Atom;
use crate::flag::{mark_raised_flags, FlagComponentPairing};
use crate::schedule::{configure_simulation_sets, SimulationSet};
pub use atomecs_kernels::destructor::*;
use bevy::prelude::*;

/// A system that deletes entities which have been marked for destruction using the [ToBeDestroyed] component.
fn delete_to_be_destroyed_entities(
    query: Query<Entity, With<ToBeDestroyed>>,
    mut commands: Commands,
) {
    query.into_iter().for_each(|entity| {
        // The atom may also have left the simulation region, and be despawned already.
        commands.entity(entity).try_despawn();
    });
}

/// Removes atoms from the simulation, in [SimulationSet::Cleanup]. It is the only part of AtomECS that does: other
/// plugins, such as [SimulationRegionPlugin](crate::sim_region::SimulationRegionPlugin), ask for atoms to be removed
/// through [RemovalRequested], and need this plugin.
///
/// See also [crate::destructor].
pub struct DestroyAtomsPlugin;
impl Plugin for DestroyAtomsPlugin {
    fn build(&self, app: &mut App) {
        configure_simulation_sets(app);
        app.add_plugins(FlagComponentPairing::<ToBeDestroyed, RemovalRequested>::default());
        app.add_systems(
            Update,
            delete_to_be_destroyed_entities
                .in_set(SimulationSet::Cleanup)
                .after(mark_raised_flags::<ToBeDestroyed, RemovalRequested>),
        );
        app.register_required_components::<Atom, RemovalRequested>();
    }
}

/// Marks an entity to be removed from the simulation by [DestroyAtomsPlugin].
///
/// The entity is removed in [SimulationSet::Cleanup]: to remove it in the same step, add this component before then.
/// On the CPU, atoms whose [RemovalRequested] flag is raised are given it early in [SimulationSet::Cleanup]. On the
/// GPU they are removed without it: see [crate::destructor].
#[derive(Default, Component)]
#[component(storage = "SparseSet")]
pub struct ToBeDestroyed;

pub mod tests {
    // These imports are actually needed! The compiler is getting confused and warning they are not.
    #[allow(unused_imports)]
    use super::*;

    #[allow(unused_imports)]
    use crate::atom::Position;

    #[test]
    fn test_to_be_destroyed_system() {
        let mut app = App::new();
        app.add_plugins(DestroyAtomsPlugin);

        let test_entity1 = app.world_mut().spawn(Position::default()).id();
        let test_entity2 = app
            .world_mut()
            .spawn(Position::default())
            .insert(ToBeDestroyed)
            .id();
        app.update();
        assert!(app.world().get_entity(test_entity1).is_ok());
        assert!(app.world().get_entity(test_entity2).is_err());
    }
}
