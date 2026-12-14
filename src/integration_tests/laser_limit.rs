//! Tests that simulations can use as many lasers as `LaserPlugin::<N>` allows, and no more.

#[cfg(test)]
mod tests {
    use crate::atom::{Atom, Force, Mass, Position, Velocity};
    use crate::initiate::NewlyCreated;
    use crate::integrator::Timestep;
    use crate::laser::{gaussian::GaussianBeam, LaserPlugin};
    use crate::laser_cooling::photons_scattered::ScatteringFluctuationsOption;
    use crate::laser_cooling::{CoolingLight, LaserCoolingPlugin};
    use crate::simulation::SimulationBuilder;
    use crate::species::Strontium88_461;
    use bevy::prelude::*;
    use nalgebra::Vector3;

    /// The force on an atom from a beam of fixed power, shared between a number of identical lasers.
    fn force<const N: usize>(lasers: usize) -> f64 {
        let mut builder = SimulationBuilder::default();
        builder.add_plugins(LaserPlugin::<N>);
        builder.add_plugins(LaserCoolingPlugin::<Strontium88_461, N>::default());
        let mut app = builder.build();
        app.insert_resource(Timestep { delta: 1.0e-6 });
        app.insert_resource(ScatteringFluctuationsOption::Off);
        for _ in 0..lasers {
            app.world_mut().spawn((
                CoolingLight::for_transition::<Strontium88_461>(-10.0, 1),
                GaussianBeam {
                    intersection: Vector3::zeros(),
                    e_radius: 0.01,
                    power: 0.1 / lasers as f64,
                    direction: Vector3::x(),
                    rayleigh_range: f64::INFINITY,
                    ellipticity: 0.0,
                },
            ));
        }
        let atom = app
            .world_mut()
            .spawn((
                Position::default(),
                Velocity {
                    vel: Vector3::new(5.0, 0.0, 0.0),
                },
                Force::default(),
                Mass { value: 88.0 },
                Strontium88_461,
                Atom,
                NewlyCreated,
            ))
            .id();
        for _ in 0..3 {
            app.update();
        }
        app.world().get::<Force>(atom).unwrap().force.x
    }

    #[test]
    fn test_number_of_lasers() {
        let one = force::<1>(1);
        assert!(one > 0.0);
        for many in [
            force::<4>(3),
            force::<4>(4),
            force::<40>(16),
            force::<40>(17),
            force::<40>(33),
            force::<40>(40),
        ] {
            assert!(
                (many / one - 1.0).abs() < 1e-9,
                "{} differs from {}",
                many,
                one
            );
        }
        assert_eq!(force::<4>(0), 0.0);
    }

    #[test]
    #[should_panic(expected = "There are more than 4 lasers in the simulation")]
    fn test_too_many_lasers() {
        force::<4>(5);
    }
}
