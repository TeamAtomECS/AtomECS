//! Tests that random numbers follow the seed, and that removed lasers leave nothing behind.

#[cfg(test)]
mod tests {
    use crate::atom::{Atom, Force, Mass, Position, Velocity};
    use crate::initiate::NewlyCreated;
    use crate::integrator::Timestep;
    use crate::laser::intensity::LaserIntensitySamplers;
    use crate::laser::{gaussian::GaussianBeam, LaserPlugin};
    use crate::laser_cooling::force::EmissionForceOption;
    use crate::laser_cooling::photons_scattered::{
        ActualPhotonsScatteredVector, ScatteringFluctuationsOption,
    };
    use crate::laser_cooling::{CoolingLight, LaserCoolingPlugin};
    use crate::random::RandomSeed;
    use crate::simulation::SimulationBuilder;
    use crate::species::Rubidium87_780D2;
    use bevy::prelude::*;
    use nalgebra::Vector3;

    const N: usize = 4;

    /// A noisy MOT along one axis, with some atoms. Returns the app and the lasers.
    fn build(seed: Option<u32>, atoms: u32) -> (App, Vec<Entity>) {
        let mut builder = SimulationBuilder::default();
        builder.add_plugins(LaserPlugin::<N>);
        builder.add_plugins(LaserCoolingPlugin::<Rubidium87_780D2, N>::default());
        let mut app = builder.build();
        if let Some(seed) = seed {
            app.insert_resource(RandomSeed(seed));
        }
        app.insert_resource(Timestep { delta: 1.0e-6 });
        app.insert_resource(ScatteringFluctuationsOption::On);
        app.insert_resource(EmissionForceOption::default());
        let lasers = [1.0, -1.0]
            .map(|direction| {
                app.world_mut()
                    .spawn((
                        CoolingLight::for_transition::<Rubidium87_780D2>(-6.0, 1),
                        GaussianBeam {
                            intersection: Vector3::zeros(),
                            e_radius: 0.01,
                            power: 0.01,
                            direction: direction * Vector3::x(),
                            rayleigh_range: f64::INFINITY,
                            ellipticity: 0.0,
                        },
                    ))
                    .id()
            })
            .to_vec();
        for i in 0..atoms {
            app.world_mut().spawn((
                Position::default(),
                Velocity {
                    vel: Vector3::new(i as f64, 0.0, 0.0),
                },
                Force::default(),
                Mass { value: 87.0 },
                Rubidium87_780D2,
                Atom,
                NewlyCreated,
            ));
        }
        (app, lasers)
    }

    fn velocities(app: &mut App) -> Vec<Vector3<f64>> {
        let mut query = app.world_mut().query::<(Entity, &Velocity)>();
        let mut atoms: Vec<_> = query.iter(app.world()).map(|(e, v)| (e, v.vel)).collect();
        atoms.sort_by_key(|(e, _)| *e);
        atoms.into_iter().map(|(_, v)| v).collect()
    }

    fn run(seed: Option<u32>) -> Vec<Vector3<f64>> {
        let (mut app, _) = build(seed, 100);
        for _ in 0..100 {
            app.update();
        }
        velocities(&mut app)
    }

    #[test]
    fn test_seed_repeats_the_simulation() {
        let first = run(Some(1));
        assert_eq!(first, run(Some(1)));
        assert_ne!(first, run(Some(2)));
        assert_ne!(run(None), run(None));
    }

    /// The values of a laser that is gone must not count towards totals, or show in output.
    #[test]
    fn test_removed_laser_leaves_no_values() {
        let (mut app, lasers) = build(None, 1);
        app.update();
        let index = |app: &App| {
            app.world()
                .get::<crate::laser::index::LaserIndex>(lasers[1])
                .unwrap()
                .index
        };
        let removed = index(&app);
        let values = |app: &mut App| {
            let mut query = app.world_mut().query::<(
                &LaserIntensitySamplers<N>,
                &ActualPhotonsScatteredVector<Rubidium87_780D2, N>,
            )>();
            let (intensity, photons) = query.single(app.world()).unwrap();
            (
                intensity.contents[removed].intensity,
                photons.contents.map(|p| p.scattered),
            )
        };
        // Scatter enough photons from each laser to be sure there are some.
        for _ in 0..1000 {
            app.update();
            if values(&mut app).1.iter().all(|p| *p > 0.0) {
                break;
            }
        }
        let (intensity, photons) = values(&mut app);
        assert!(intensity > 0.0 && photons[removed] > 0.0);

        app.world_mut().despawn(lasers[1]);
        app.update();
        let (intensity, photons) = values(&mut app);
        assert!(intensity.is_nan());
        assert_eq!(photons[removed], 0.0);
    }
}
