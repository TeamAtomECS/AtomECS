//! A module responsible for initiating newly created atoms.
//!
//! When new atoms are added to the simulation, a [NewlyCreated] component is attached. This
//! provides a signal that systems can use to identify which atoms are new, for example to log
//! them or to give them components with values that depend on the atom.
//!
//! Components that every atom needs, with default values, are instead declared as required
//! components by the plugins that use them, so that Bevy adds them when the atom is made. For
//! instance, the `magnetics` module requires a
//! [MagneticFieldSampler](crate::magnetic::MagneticFieldSampler) on every
//! [Atom](crate::atom::Atom), so that the `magnetics` systems can calculate fields at each atom's
//! location.
//!
//! This module defines the [NewlyCreated] component, and also the system responsible for
//! cleaning up these components each integration step.

use crate::schedule::{configure_simulation_sets, SimulationSet};
use bevy::prelude::*;

/// A marker component that indicates an entity has been created within the last frame.
///
/// It lets systems identify atoms created since the last step, for example to log them, or to give them components with
/// values that depend on the atom. Components that every atom needs with default values are required components of
/// [Atom](crate::atom::Atom) or of the atom's species instead, and are present from the moment the atom is made.
#[derive(Component, Default)]
pub struct NewlyCreated;

/// Removes [NewlyCreated] marker components from atoms.
///
/// The marker is originally added to atoms when they are first added to the simulation, which allows other systems
/// to identify them.
///
/// ## When does this system run?
///
/// This system runs before [`SimulationSet::Create`], so it only sees atoms flagged as [NewlyCreated] in the previous frame.
/// Otherwise, atoms could lose the marker before any components are attached to them.
///
/// It runs after the [`InitiateSet::AttachToNewlyCreated`] systems have attached the required
/// components. The marker itself stays until the commands are applied at the end of the step.
fn deflag_new_atoms(mut commands: Commands, query: Query<Entity, With<NewlyCreated>>) {
    for ent in query.iter() {
        commands.entity(ent).remove::<NewlyCreated>();
    }
}

/// System set, in the [`Update`] schedule, for systems that attach per-atom
/// components to [NewlyCreated] atoms.
///
/// Any system that reads the [NewlyCreated] marker to attach components should be registered in
/// this set. It is part of [`SimulationSet::Initialise`], and [`deflag_new_atoms`] is ordered
/// after it, so the attachment always happens before the marker is removed. Components with
/// default values are better declared as required components, as the `magnetic`, `laser`,
/// `laser_cooling` and `sim_region` modules do for their samplers.
#[derive(PartialEq, Clone, Hash, Debug, Eq, SystemSet)]
pub enum InitiateSet {
    /// Systems that attach per-atom components to [NewlyCreated] atoms.
    AttachToNewlyCreated,
}

pub struct InitiatePlugin;
impl Plugin for InitiatePlugin {
    fn build(&self, app: &mut App) {
        configure_simulation_sets(app);
        app.add_systems(
            Update,
            deflag_new_atoms
                .after(SimulationSet::Initialise)
                // These sets do not need the marker to be gone, so avoid a sync point.
                .before_ignore_deferred(SimulationSet::Create)
                .before_ignore_deferred(SimulationSet::Cleanup),
        );
    }
}

pub mod tests {
    #[allow(unused_imports)]
    use super::*;

    /// Test the [NewlyCreated] component is properly removed from atoms after an update.
    #[test]
    fn test_deflag_new_atoms_system() {
        let mut app = App::new();
        app.add_plugins(InitiatePlugin);

        let test_entity = app.world_mut().spawn(NewlyCreated).id();
        app.update();
        assert!(!app.world().entity(test_entity).contains::<NewlyCreated>());
    }
}
