//! The order of systems within a simulation step.
//!
//! One call to `app.update()` performs one step. All simulation systems run in bevy's [Update]
//! schedule, where [SimulationSet] names the parts of a step and [configure_simulation_sets]
//! orders them:
//!
//! ```text
//! Move -> Initialise -> Ramp -> SampleFields -+-> Scatter -+-> Kick -> Output -> Cleanup -+-> Collide
//!              |             -> SampleLasers -+-> Forces --+                              |
//!              +-> Create -----------------------------------------------------------------+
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
//! lost. The simulation panics on the first step if it finds such a system:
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

use crate::atom::Force;
use crate::initiate::InitiateSet;
use crate::clear::clear_values;
use crate::integrator::{velocity_verlet_integrate_velocity, IntegrationSet};
use crate::laser::LaserSystemsSet;
use crate::magnetic::MagneticSystemsSet;
use bevy::ecs::schedule::graph::{DiGraph, Direction};
use bevy::ecs::schedule::{
    FlattenedDependencies, NodeId, ScheduleBuildError, ScheduleBuildPass, ScheduleGraph, SystemKey,
    SystemSetKey,
};
use bevy::ecs::system::{System, SystemAccess};
use bevy::platform::hash::FixedHasher;
use bevy::prelude::*;
use indexmap::IndexSet;
use std::collections::HashSet;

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
    /// Velocities are advanced using the mean of the previous and current force.
    Kick,
    /// Data is written to file, memory or console.
    ///
    /// Positions, velocities and forces are all those at the end of this step, but velocities do not
    /// yet include collisions. Atoms which are removed in this step are still present.
    Output,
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
    app.edit_schedule(Update, |schedule| {
        schedule.add_build_pass(CheckForceSystemsPass);
    });
    app.configure_sets(
        Update,
        (
            Initialise.after(Move),
            Ramp.after(Initialise),
            (SampleFields, SampleLasers).after(Ramp),
            (Scatter, Forces).after(SampleFields).after(SampleLasers),
            Kick.after(Scatter).after(Forces),
            Output.after(Kick),
            Cleanup.after(Output),
            // Creating atoms can be slow, so let it overlap with everything else.
            Create.after(Initialise),
            Collide.after(Cleanup).after(Create),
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

/// Panics if a system writes to [Force] but has no order relative to the integrator, as part of its
/// contribution could then be lost without any sign of a problem.
///
/// Exclusive systems are not checked, because bevy does not know which components they use.
#[derive(Debug)]
pub(crate) struct CheckForceSystemsPass;
impl ScheduleBuildPass for CheckForceSystemsPass {
    type EdgeOptions = ();

    fn add_dependency(&mut self, _from: NodeId, _to: NodeId, _options: Option<&()>) {}

    fn collapse_set(
        &mut self,
        _set: SystemSetKey,
        _systems: &IndexSet<SystemKey, FixedHasher>,
        _dependency_flattening: &DiGraph<NodeId>,
    ) -> impl Iterator<Item = (NodeId, NodeId)> {
        std::iter::empty()
    }

    fn build(
        &mut self,
        world: &mut World,
        graph: &mut ScheduleGraph,
        dependency_flattened: FlattenedDependencies<'_>,
    ) -> Result<(), ScheduleBuildError> {
        let force = world.register_component::<Force>();
        let integrator = [
            IntoSystem::into_system(clear_values::<Force>).system_type(),
            IntoSystem::into_system(velocity_verlet_integrate_velocity).system_type(),
        ];

        // Finds all systems which are ordered before or after the given one.
        let ordered_with = |system: SystemKey| {
            let mut found = HashSet::from([system]);
            for direction in [Direction::Incoming, Direction::Outgoing] {
                let mut to_visit = vec![system];
                while let Some(next) = to_visit.pop() {
                    for neighbor in dependency_flattened.neighbors_directed(next, direction) {
                        if found.insert(neighbor) {
                            to_visit.push(neighbor);
                        }
                    }
                }
            }
            found
        };
        let ordered_with_integrator: Vec<_> = graph
            .systems
            .iter()
            .filter(|(_, system, _)| integrator.contains(&system.system_type()))
            .map(|(key, _, _)| ordered_with(key))
            .collect();

        for (key, system, _) in graph.systems.iter() {
            let writes_force = match graph.systems[key].access() {
                SystemAccess::Shared(access) => access.combined_access().has_write(force),
                _ => false,
            };
            if writes_force && ordered_with_integrator.iter().any(|o| !o.contains(&key)) {
                panic!(
                    "System `{}` writes to `Force`, but may run before the force is cleared or after it \
                    is used. Add it with `.in_set(SimulationSet::Forces)`. See `atomecs::schedule`.",
                    system.name()
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atom::{Atom, Mass, Position, Velocity};
    use crate::atom_sources::{AtomSourcePlugin, VelocityCap};
    use crate::collisions::{
        ApplyCollisionsOption, CollisionParameters, CollisionPlugin, CollisionsTracker,
    };
    use crate::constant::AMU;
    use crate::dipole::DipolePlugin;
    use crate::integrator::{IntegrationPlugin, OldForce, Timestep};
    use crate::laser::gaussian::GaussianBeam;
    use crate::laser::LaserPlugin;
    use crate::laser_cooling::{repump::RepumpPlugin, LaserCoolingPlugin};
    use crate::magnetic::analytic::{AnalyticField, AnalyticFieldPlugin};
    use crate::magnetic::top::UniformFieldRotator;
    use crate::output::file::{FileOutputPlugin, Text};
    use crate::ramp::RampPlugin;
    use crate::simulation::SimulationBuilder;
    use crate::species::{Rubidium87_780D2, Strontium88, Strontium88_461};
    use bevy::ecs::schedule::{LogLevel, ScheduleBuildSettings};
    use nalgebra::Vector3;
    use std::any::TypeId;

    const N: usize = 6;

    #[crate::gpu_component]
    #[derive(Component, Clone, Copy)]
    struct UserField<const ID: usize>;
    impl<const ID: usize> AnalyticField for UserField<ID> {
        fn get_field(&self, _origin: Vector3<f64>, _field_point: Vector3<f64>) -> Vector3<f64> {
            Vector3::zeros()
        }
    }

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
        // With and without the optional plugins
        for optional in [false, true] {
            let mut app = build_simulation();
            add_collisions(&mut app);
            app.add_plugins(AnalyticFieldPlugin::<UserField<0>, 10_000>::default());
            app.add_plugins(AnalyticFieldPlugin::<UserField<1>, 10_000>::default());
            if optional {
                app.add_plugins(crate::magnetic::grid::MagneticGridPlugin);
                app.add_plugins(RepumpPlugin::<Strontium88_461>::new(0.0));
                app.add_plugins(RepumpPlugin::<Rubidium87_780D2>::new(0.0));
            }
            let path = std::env::temp_dir().join(format!(
                "atomecs_ambiguity_{}_{optional}",
                std::process::id()
            ));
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

        // One after `Initialise`, and one in `Cleanup` so that atoms whose `RemovalRequested` flag was raised are marked
        // `ToBeDestroyed` before they are removed.
        assert_eq!(count_sync_points(build_simulation()), 2);

        let mut app = build_simulation();
        add_collisions(&mut app);
        assert_eq!(count_sync_points(app), 4);
    }

    fn push_atoms(mut query: Query<&mut Force>) {
        for mut force in query.iter_mut() {
            force.force.x += 1.0;
        }
    }

    #[test]
    #[should_panic(expected = "writes to `Force`")]
    fn test_unordered_force_system_panics() {
        let mut app = build_simulation();
        app.add_systems(Update, push_atoms);
        app.update();
    }

    #[test]
    fn test_ordered_force_systems_are_accepted() {
        let mut app = build_simulation();
        app.add_systems(Update, push_atoms.in_set(SimulationSet::Forces));
        app.add_systems(Update, push_atoms.after(SimulationSet::Kick));
        app.update();
    }

    /// Output must see the velocity at the same time as the position.
    #[test]
    fn test_output_sees_final_velocity() {
        #[derive(Resource)]
        struct Output(f64);

        let mut app = App::new();
        app.add_plugins(IntegrationPlugin);
        app.insert_resource(Timestep { delta: 1.0 });
        app.insert_resource(Output(0.0));
        app.add_systems(Update, push_atoms.in_set(SimulationSet::Forces));
        app.add_systems(
            Update,
            (|query: Query<&Velocity>, mut output: ResMut<Output>| {
                output.0 = query.single().unwrap().vel.x;
            })
            .in_set(SimulationSet::Output),
        );
        let atom = app
            .world_mut()
            .spawn((
                Atom,
                Position::default(),
                Velocity {
                    vel: Vector3::zeros(),
                },
                Force::default(),
                OldForce::default(),
                Mass { value: 1.0 / AMU },
            ))
            .id();
        for _ in 0..3 {
            app.update();
            let velocity = app.world().get::<Velocity>(atom).unwrap().vel.x;
            assert!(velocity > 0.0);
            assert_eq!(app.world().resource::<Output>().0, velocity);
        }
    }
}
