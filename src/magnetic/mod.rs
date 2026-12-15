//! Magnetic fields and zeeman shift

use bevy::prelude::*;

use crate::{
    clear::clear_values,
    gravity::apply_gravitational_forces,
    initiate::NewlyCreated,
    schedule::{configure_simulation_sets, SimulationSet},
};

pub mod analytic;
pub mod grid;
pub mod top;
// Includes `force`, `quadrupole` and `uniform`. The module `analytic` above takes the place of the one in `kernels`.
pub use atomecs_kernels::magnetic::*;

/// Attachs the MagneticFieldSampler component to newly created atoms.
/// This allows other magnetic Systems to interact with the atom, eg to calculate fields at their location.
fn attach_field_samplers_to_new_atoms(
    query: Query<Entity, (With<NewlyCreated>, Without<MagneticFieldSampler>)>,
    mut commands: Commands,
) {
    for entity in query.iter() {
        commands
            .entity(entity)
            .insert(MagneticFieldSampler::default());
    }
}

#[derive(PartialEq, Clone, Hash, Debug, Eq, SystemSet)]
pub enum MagneticSystemsSet {
    Set,
    SampleFields,
}

/// A plugin responsible for calculating magnetic fields.
///
/// See the [crate::magnetic] module for more information. To add your own type of field, see [analytic::AnalyticFieldPlugin].
pub struct MagneticsPlugin;
impl Plugin for MagneticsPlugin {
    fn build(&self, app: &mut App) {
        //add_magnetics_systems_to_dispatch(&mut builder.dispatcher_builder, &[]);

        // These fields know their exact gradients.
        const NO_STEP: u32 = 0;

        configure_simulation_sets(app);
        app.add_systems(Update,
            (
                top::rotate_uniform_fields.in_set(SimulationSet::Ramp),
                clear_values::<MagneticFieldSampler>
                    .in_set(SimulationSet::SampleFields)
                    .before(MagneticSystemsSet::SampleFields),
                // These all write to the sampler so cannot overlap. Chain them, so that rounding is reproducible.
                (
                    analytic::calculate_field_contributions::<quadrupole::QuadrupoleField3D, NO_STEP>,
                    analytic::calculate_field_contributions::<quadrupole::QuadrupoleField2D, NO_STEP>,
                    analytic::calculate_field_contributions::<uniform::UniformMagneticField, NO_STEP>,
                    // Lets the GPU backend skip a sync when there are no grids.
                    grid::sample_magnetic_grids.run_if(any_with_component::<grid::PrecalculatedMagneticFieldGrid>),
                )
                    .chain()
                    .in_set(MagneticSystemsSet::SampleFields),
                calculate_magnetic_field_magnitude
                    .in_set(SimulationSet::SampleFields)
                    .after(MagneticSystemsSet::SampleFields),
                calculate_magnetic_field_magnitude_gradient
                    .in_set(SimulationSet::SampleFields)
                    .after(calculate_magnetic_field_magnitude),
                force::apply_magnetic_forces
                    .in_set(SimulationSet::Forces)
                    .after(apply_gravitational_forces),
            )
                .in_set(MagneticSystemsSet::Set),
        );
        app.add_systems(
            Update,
            attach_field_samplers_to_new_atoms
                .in_set(crate::initiate::InitiateSet::AttachToNewlyCreated),
        );
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::{
        atom::{Atom, Position},
        integrator::{AtomECSBatchStrategy, Step, Timestep},
    };
    use nalgebra::Vector3;

    #[test]
    fn test_magnetics_plugin() {
        let mut app = App::new();
        app.add_plugins(MagneticsPlugin);
        app.insert_resource(AtomECSBatchStrategy::default());
        app.insert_resource(Timestep::default());
        app.insert_resource(Step::default());
        //test_world.insert(crate::integrator::Step { n: 0 });
        //test_world.insert(crate::integrator::Timestep { delta: 1.0e-6 });

        app.world_mut()
            .spawn(uniform::UniformMagneticField {
                field: Vector3::new(2.0, 0.0, 0.0),
            })
            .insert(quadrupole::QuadrupoleField3D::gauss_per_cm(
                100.0,
                Vector3::z(),
            ))
            .insert(Position {
                pos: Vector3::new(0.0, 0.0, 0.0),
            });

        let test_entity = app
            .world_mut()
            .spawn(Position {
                pos: Vector3::new(1.0, 1.0, 1.0),
            })
            .insert((Atom, MagneticFieldSampler::default()))
            .id();

        app.update();

        let sampler = app
            .world()
            .entity(test_entity)
            .get::<MagneticFieldSampler>()
            .expect("Cannot find entity");
        assert_eq!(sampler.field, Vector3::new(2.0 + 1.0, 1.0, -2.0));
    }

    /// Tests that magnetic field samplers are added to newly created atoms.
    #[test]
    fn test_field_samplers_are_added() {
        let mut app = App::new();
        app.insert_resource(Step { n: 0 });
        app.insert_resource(AtomECSBatchStrategy::default());
        app.insert_resource(Timestep { delta: 1.0e-6 });
        app.add_plugins(MagneticsPlugin);
        let sampler_entity = app.world_mut().spawn(NewlyCreated).id();
        app.update();
        assert!(app
            .world()
            .entity(sampler_entity)
            .contains::<MagneticFieldSampler>());
    }

    // Test correct calculation of magnetic field gradient
    #[test]

    fn test_magnetic_gradient_system() {
        let mut app = App::new();
        app.insert_resource(Step { n: 0 });
        app.insert_resource(AtomECSBatchStrategy::default());
        app.insert_resource(Timestep { delta: 1.0e-6 });

        let atom1 = app
            .world_mut()
            .spawn(Position {
                pos: Vector3::new(2.0, 1.0, -5.0),
            })
            .insert((Atom, MagneticFieldSampler::default()))
            .id();

        app.world_mut()
            .spawn(quadrupole::QuadrupoleField3D::gauss_per_cm(
                2.0,
                Vector3::z(),
            ))
            .insert(Position {
                pos: Vector3::new(0.0, 0.0, 0.0),
            });

        app.world_mut()
            .spawn(quadrupole::QuadrupoleField3D::gauss_per_cm(
                1.0,
                Vector3::z(),
            ))
            .insert(Position {
                pos: Vector3::new(0.0, 0.0, 0.0),
            });

        app.add_plugins(MagneticsPlugin);
        app.update();

        let test_gradient = app
            .world()
            .entity(atom1)
            .get::<MagneticFieldSampler>()
            .expect("entity not found")
            .gradient;

        assert_approx_eq::assert_approx_eq!(test_gradient[0], 5.8554e-3, 1e-6_f64);
        assert_approx_eq::assert_approx_eq!(test_gradient[1], 2.9277e-3, 1e-6_f64);
        assert_approx_eq::assert_approx_eq!(test_gradient[2], -0.058554, 1e-6_f64);
    }
}
