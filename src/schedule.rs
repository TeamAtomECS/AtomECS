//! The order of systems within a simulation step.
//!
//! One call to `app.update()` performs one step. All simulation systems run in bevy's [Update]
//! schedule, where [SimulationSet] names the parts of a step and [configure_simulation_sets]
//! orders them:
//!
//! ```text
//! Move -> Initialise -> Ramp -> SampleFields -+-> Scatter -+-> Output -+-> Kick --+-> Collide
//!              |             -> SampleLasers -+-> Forces --+           +-> Cleanup-+
//!              +-> Create ---------------------------------------------------------+
//! ```
//!
//! Parts which are not joined by arrows do not depend on each other, and may overlap in time.
//!
//! # Adding your own systems
//!
//! A system added to [Update] without any ordering can run at *any* point of the step, so always
//! place systems that touch atoms in one of these sets. In particular, a system which adds to
//! [Force](crate::atom::Force) must be in [SimulationSet::Forces]. Outside of it, the system may
//! run before the force is cleared or after it is used, and all or half of its contribution is
//! silently lost:
//!
//! ```
//! use atomecs::atom::Force;
//! use atomecs::integrator::IntegrationPlugin;
//! use atomecs::schedule::SimulationSet;
//! use bevy::prelude::*;
//!
//! fn push_atoms(mut query: Query<&mut Force>) {
//!     for mut force in query.iter_mut() {
//!         force.force.x += 1.0e-27;
//!     }
//! }
//!
//! let mut app = App::new();
//! app.add_plugins(IntegrationPlugin);
//! app.add_systems(Update, push_atoms.in_set(SimulationSet::Forces));
//! app.update();
//! ```
//!
//! # Commands
//!
//! Entities and components changed through `Commands` only appear at a sync point, which stops all
//! other systems while it runs. Bevy inserts one wherever a system with `Commands` is ordered
//! before another system. A step has a single sync point after [SimulationSet::Initialise], and
//! applies the remaining commands when [Update] ends. (Collisions need two more, see
//! [CollisionPlugin](crate::collisions::CollisionPlugin).)

use crate::initiate::InitiateSet;
use crate::integrator::IntegrationSet;
use crate::laser::LaserSystemsSet;
use crate::magnetic::MagneticSystemsSet;
use bevy::prelude::*;

/// The parts of a simulation step. See [crate::schedule] for their order.
#[derive(PartialEq, Eq, Clone, Copy, Hash, Debug, SystemSet)]
pub enum SimulationSet {
    /// Positions are advanced using the force of the previous step, which is then stored and cleared.
    /// The [Step](crate::integrator::Step) counter increases.
    Move,
    /// Components are attached to [NewlyCreated](crate::initiate::NewlyCreated) atoms, new lasers
    /// and new atom sources. They are present in all later sets.
    Initialise,
    /// Time-dependent lasers and fields take their values for this step.
    Ramp,
    /// Magnetic fields are sampled at the position of each atom.
    SampleFields,
    /// Laser intensities, intensity gradients and Doppler shifts are sampled for each atom.
    SampleLasers,
    /// The number of photons each atom scatters is calculated.
    Scatter,
    /// Contributions are added to [Force](crate::atom::Force).
    ///
    /// Starts once fields and lasers are sampled, but does not wait for [SimulationSet::Scatter]:
    /// a force which depends on scattered photons must also be `.after(SimulationSet::Scatter)`.
    Forces,
    /// Data is written to file, memory or console.
    ///
    /// Positions and forces are those of this step, velocities are from before the [SimulationSet::Kick].
    Output,
    /// Velocities are advanced using the mean of the previous and current force.
    Kick,
    /// Atoms are removed from the simulation.
    Cleanup,
    /// Atom sources create new atoms, which take part in the simulation from the next step.
    Create,
    /// Atoms collide with each other. Sees the atoms after removals and additions.
    Collide,
}

/// Orders the [SimulationSet]s in the [Update] schedule.
///
/// Every plugin which uses the sets calls this, so that plugins also work on their own. Calling it
/// more than once has no further effect.
pub fn configure_simulation_sets(app: &mut App) {
    use SimulationSet::*;
    app.configure_sets(
        Update,
        (
            Initialise.after(Move),
            Ramp.after(Initialise),
            (SampleFields, SampleLasers).after(Ramp),
            (Scatter, Forces).after(SampleFields).after(SampleLasers),
            Output.after(Scatter).after(Forces),
            (Kick, Cleanup).after(Output),
            // Creating atoms can be slow, so let it overlap with everything else.
            Create.after(Initialise),
            Collide.after(Kick).after(Cleanup).after(Create),
        ),
    );
    app.configure_sets(
        Update,
        (
            IntegrationSet::BeginIntegration.in_set(Move),
            IntegrationSet::EndIntegration.in_set(Kick),
            InitiateSet::AttachToNewlyCreated.in_set(Initialise),
            MagneticSystemsSet::SampleFields.in_set(SampleFields),
            LaserSystemsSet::Set.in_set(SampleLasers),
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atom_sources::{AtomSourcePlugin, VelocityCap};
    use crate::collisions::{
        ApplyCollisionsOption, CollisionParameters, CollisionPlugin, CollisionsTracker,
    };
    use crate::dipole::DipolePlugin;
    use crate::laser::gaussian::GaussianBeam;
    use crate::laser::LaserPlugin;
    use crate::laser_cooling::LaserCoolingPlugin;
    use crate::magnetic::top::UniformFieldRotator;
    use crate::output::file::{FileOutputPlugin, Text};
    use crate::ramp::RampPlugin;
    use crate::simulation::SimulationBuilder;
    use crate::species::{Rubidium87_780D2, Strontium88, Strontium88_461};
    use bevy::ecs::schedule::{LogLevel, ScheduleBuildSettings};
    use bevy::ecs::system::System;
    use std::any::TypeId;

    const N: usize = 6;

    /// A simulation with (nearly) all plugins, except for collisions.
    fn build_simulation() -> App {
        let mut builder = SimulationBuilder::default();
        builder.add_plugins(LaserPlugin::<N>);
        builder.add_plugins(LaserCoolingPlugin::<Strontium88_461, N>::default());
        builder.add_plugins(LaserCoolingPlugin::<Rubidium87_780D2, N>::default());
        builder.add_plugins(DipolePlugin::<N>);
        builder.add_plugins(AtomSourcePlugin::<Strontium88>::default());
        builder.add_plugins(RampPlugin::<GaussianBeam>::default());
        builder.add_plugins(RampPlugin::<UniformFieldRotator>::default());
        let mut app = builder.build();
        app.insert_resource(VelocityCap { value: 200.0 });
        app
    }

    fn add_collisions(app: &mut App) {
        app.add_plugins(CollisionPlugin);
        app.insert_resource(ApplyCollisionsOption {
            apply_collision: true,
        });
        app.insert_resource(CollisionParameters {
            macroparticle: 1.0,
            box_number: 1,
            box_width: 1.0,
            sigma: 0.0,
            collision_limit: 1.0,
        });
        app.insert_resource(CollisionsTracker {
            num_collisions: Vec::new(),
            num_particles: Vec::new(),
            num_atoms: Vec::new(),
        });
    }

    /// Fails if two systems access the same data without a defined order.
    ///
    /// To fix a failure, order the two systems. Only use `ambiguous_with` if the order does not
    /// change the result.
    #[test]
    fn test_no_ambiguous_systems() {
        let mut app = build_simulation();
        add_collisions(&mut app);
        let path = std::env::temp_dir().join(format!("atomecs_ambiguity_{}", std::process::id()));
        app.add_plugins(FileOutputPlugin::<crate::atom::Velocity, Text>::new(
            path.to_str().unwrap().to_string(),
            1,
        ));
        app.edit_schedule(Update, |schedule| {
            schedule.set_build_settings(ScheduleBuildSettings {
                ambiguity_detection: LogLevel::Error,
                ..default()
            });
        });
        app.update();
        std::fs::remove_file(path).unwrap();
    }

    /// Sync points stop all other systems, so a step should not gain more of them by accident.
    #[test]
    fn test_number_of_sync_points() {
        fn count_sync_points(mut app: App) -> usize {
            app.update();
            app.get_schedule(Update)
                .unwrap()
                .systems()
                .unwrap()
                .filter(|(_, system)| system.system_type() == TypeId::of::<ApplyDeferred>())
                .count()
        }

        assert_eq!(count_sync_points(build_simulation()), 1);

        let mut app = build_simulation();
        add_collisions(&mut app);
        assert_eq!(count_sync_points(app), 3);
    }
}
