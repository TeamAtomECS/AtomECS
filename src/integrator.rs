//! Implements systems to integrate trajectories.

use crate::atom::Force;
use crate::clear::clear_values;
use crate::initiate::{InitiateSet, NewlyCreated};
use crate::random::RandomSeed;
use crate::schedule::configure_simulation_sets;
pub use atomecs_kernels::integrator::*;
use bevy::prelude::*;

/// Adds [OldForce] components to [NewlyCreated] atoms.
fn add_old_force_to_new_atoms(
    mut commands: Commands,
    query: Query<Entity, (With<NewlyCreated>, Without<OldForce>)>,
) {
    for ent in query.iter() {
        commands.entity(ent).insert(OldForce::default());
    }
}

#[derive(Debug, Hash, PartialEq, Eq, Clone, SystemSet)]
pub enum IntegrationSet {
    IntegrationSystems,
    BeginIntegration,
    EndIntegration,
}

pub struct IntegrationPlugin;
impl Plugin for IntegrationPlugin {
    fn build(&self, app: &mut App) {
        app.world_mut().insert_resource(AtomECSBatchStrategy::default());
        app.world_mut().insert_resource(Step::default());
        app.world_mut().insert_resource(Timestep::default());
        app.init_resource::<RandomSeed>();
        // The two halves of the integrator sandwich the systems which add to `Force`, see `SimulationSet::Forces`.
        configure_simulation_sets(app);
        app.add_systems(Update, (
            (
                increment_step,
                velocity_verlet_integrate_position,
                // Force is zero at the start of each step, before systems add to it.
                clear_values::<Force>,
            )
                .chain()
                .in_set(IntegrationSet::BeginIntegration),
            add_old_force_to_new_atoms.in_set(InitiateSet::AttachToNewlyCreated),
            velocity_verlet_integrate_velocity.in_set(IntegrationSet::EndIntegration),
        ));
    }
}

pub mod tests {
    #[allow(unused_imports)]
    use super::*;
    #[allow(unused_imports)]
    use crate::{atom::*, constant};
    #[allow(unused_imports)]
    use nalgebra::Vector3;

    #[test]
    fn test_add_old_force_system() {
        let mut app = App::new();
        app.add_plugins(IntegrationPlugin);

        let test_entity = app.world_mut().spawn(NewlyCreated).id();
        app.update();
        assert!(
            app.world().entity(test_entity).contains::<OldForce>(),
            "OldForce component not added to test entity."
        );
    }

    #[test]
    fn test_velocity_verlet_integration() {
        let mut app = App::new();
        app.add_plugins(IntegrationPlugin);

        fn get_force_for_test() -> Vector3<f64> {
            Vector3::new(1.0, 0.0, 0.0)
        }

        fn set_force_for_testing(mut query: Query<&mut Force>) {
            for mut force in query.iter_mut() {
                force.force = get_force_for_test();
            }
        }

        app.add_systems(Update, set_force_for_testing.in_set(crate::schedule::SimulationSet::Forces));

        // create a particle with known force and mass
        let force = get_force_for_test();
        let mass = 1.0;

        let test_entity = app
            .world_mut()
            .spawn((Atom, Position::default()))
            .insert(Velocity {
                vel: Vector3::new(0.0, 0.0, 0.0),
            })
            .insert(Force { force })
            .insert(OldForce(Force { force }))
            .insert(Mass {
                value: mass / constant::AMU,
            })
            .id();

        let dt = 1.0e-3;
        app.world_mut().insert_resource(Timestep { delta: dt });

        // run simulation loop 1_000 times.
        
        let n_steps = 50000;
        for _i in 0..n_steps {
            app.update()
        }

        let a = force / mass;
        let expected_v = a * (n_steps as f64 * dt);

        assert_approx_eq::assert_approx_eq!(
            expected_v.norm(),
            app.world()
                .entity(test_entity)
                .get::<Velocity>()
                .expect("test_entity does not have velocity.")
                .vel
                .norm(),
            expected_v.norm() * 0.01
        );

        let expected_x = a * (n_steps as f64 * dt).powi(2) / 2.0;
        assert_approx_eq::assert_approx_eq!(
            expected_x.norm(),
            app.world()
                .entity(test_entity)
                .get::<Position>()
                .expect("test_entity does not have velocity.")
                .pos
                .norm(),
            expected_x.norm() * 0.01
        );
    }
}
