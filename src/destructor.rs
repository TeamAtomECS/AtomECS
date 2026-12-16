//! Systems and Components used to delete atoms from the simulation.
//!
//! Removing atoms that will not be of interest for further simulation (eg, those that escape the trapping region)
//! ensures that time will not be wasted simulating them. An atom is removed in [SimulationSet::Cleanup] if it is
//! marked [ToBeDestroyed], or if its [RemovalRequested] flag is raised, as `#[per_atom]` functions can do.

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

/// This plugin implements removal of atoms marked as [ToBeDestroyed], or whose [RemovalRequested] flag is raised.
///
/// See also [crate::destructor].
pub struct DestroyAtomsPlugin;
impl Plugin for DestroyAtomsPlugin {
    fn build(&self, app: &mut App) {
        add_removal(app);
    }
}

/// Removes atoms as [DestroyAtomsPlugin] does. Other plugins that ask for atoms to be removed add it too, which is
/// why it is not a plugin, which could only be added once.
pub(crate) fn add_removal(app: &mut App) {
    if app.world().contains_resource::<RemovalAdded>() {
        return;
    }
    app.init_resource::<RemovalAdded>();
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

/// [add_removal] has run.
#[derive(Resource, Default)]
struct RemovalAdded;

/// Marks an entity to be removed from the simulation by [DestroyAtomsPlugin].
///
/// The entity is removed in [SimulationSet::Cleanup]: to remove it in the same step, add this component before then.
/// Atoms whose [RemovalRequested] flag is raised are given it early in [SimulationSet::Cleanup].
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
