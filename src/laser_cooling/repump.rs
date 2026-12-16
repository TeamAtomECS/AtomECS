//! Handling of dark states and repumping

use crate::flag::FlagComponentPairing;
use crate::schedule::SimulationSet;
pub use atomecs_kernels::laser_cooling::repump::*;
use bevy::prelude::*;
use std::marker::PhantomData;

use super::transition::TransitionComponent;
use super::LaserCoolingSystemsSet;

/// Loses atoms of species `T` into dark states: each photon they scatter may depump them. Add it after the
/// [LaserCoolingPlugin](super::LaserCoolingPlugin) of `T`.
///
/// The chance is kept in the [RepumpLoss] resource, which may be changed during a simulation. It is shared by every
/// species. Atoms that fall into a dark state have their transition disabled, and are marked [Dark].
pub struct RepumpPlugin<T> {
    depump_chance: f64,
    marker: PhantomData<T>,
}
impl<T> RepumpPlugin<T> {
    /// `depump_chance`: see [RepumpLoss::depump_chance].
    pub fn new(depump_chance: f64) -> Self {
        Self {
            depump_chance,
            marker: PhantomData,
        }
    }
}
impl<T: TransitionComponent> Plugin for RepumpPlugin<T> {
    fn build(&self, app: &mut App) {
        app.insert_resource(RepumpLoss {
            depump_chance: self.depump_chance,
        });
        app.register_required_components::<T, BecameDark>();
        // Shared by the species.
        if !app.is_plugin_added::<FlagComponentPairing<Dark, BecameDark>>() {
            app.add_plugins(FlagComponentPairing::<Dark, BecameDark>::default());
            app.configure_sets(
                Update,
                RepumpSet::MakeAtomsDark
                    // Each species only raises `BecameDark`, so the order does not matter.
                    .ambiguous_with(RepumpSet::MakeAtomsDark)
                    .in_set(LaserCoolingSystemsSet::Set)
                    .after(SimulationSet::Scatter)
                    .before(SimulationSet::Cleanup),
            );
        }
        app.add_systems(
            Update,
            make_atoms_dark::<T>.in_set(RepumpSet::MakeAtomsDark),
        );
    }
}

/// Systems of [RepumpPlugin]
#[derive(PartialEq, Eq, Clone, Copy, Hash, Debug, SystemSet)]
pub enum RepumpSet {
    /// Atoms of every species fall into dark states.
    MakeAtomsDark,
}

/// Marks that a transition of this atom is disabled because the atom has fallen into a dark state. Added early in
/// [SimulationSet::Cleanup] to atoms whose [BecameDark] flag is raised.
///
/// This only records the reason. Whether the atom scatters light is determined by
/// [TransitionStatus](super::transition::TransitionStatus). To repump an atom, enable the transition again, remove
/// this marker, and lower [BecameDark].
#[derive(Component, Default)]
#[component(storage = "SparseSet")]
pub struct Dark;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atom::{Atom, Force, Mass, Position, Velocity};
    use crate::initiate::NewlyCreated;
    use crate::integrator::Timestep;
    use crate::laser::{gaussian::GaussianBeam, LaserPlugin};
    use crate::laser_cooling::force::EmissionForceOption;
    use crate::laser_cooling::photons_scattered::{
        ActualPhotonsScatteredVector, ScatteringFluctuationsOption,
    };
    use crate::laser_cooling::transition::TransitionStatus;
    use crate::laser_cooling::{CoolingLight, LaserCoolingPlugin};
    use crate::simulation::SimulationBuilder;
    use crate::species::Strontium88_461;
    use nalgebra::Vector3;

    const N: usize = 4;

    #[test]
    fn test_if_loss() {
        let count = |depump_chance: f64, photons: f64| {
            let repump = RepumpLoss { depump_chance };
            (0..100_000).filter(|_| repump.if_loss(photons)).count() as f64 / 100_000.0
        };
        assert_eq!(count(0.0, 10.0), 0.0);
        assert_eq!(count(0.5, 0.0), 0.0);
        assert_eq!(count(1.0, 1.0), 1.0);
        // Lost to the first or second photon. The tolerance is six standard errors.
        assert!((count(0.1, 2.0) - 0.19).abs() < 0.0075);
    }

    /// One atom in one resonant laser beam.
    fn build_simulation(fluctuations: ScatteringFluctuationsOption) -> (App, Entity) {
        let mut builder = SimulationBuilder::default();
        builder.add_plugins(LaserPlugin::<N>);
        builder.add_plugins(LaserCoolingPlugin::<Strontium88_461, N>::default());
        // Never depumps, until a test changes the chance.
        builder.add_plugins(RepumpPlugin::<Strontium88_461>::new(0.0));
        let mut app = builder.build();
        app.insert_resource(Timestep { delta: 1.0e-6 });
        app.insert_resource(fluctuations);
        app.insert_resource(EmissionForceOption::default());
        app.world_mut().spawn((
            CoolingLight::for_transition::<Strontium88_461>(0.0, 1),
            GaussianBeam {
                intersection: Vector3::zeros(),
                e_radius: 0.01,
                power: 0.1,
                direction: Vector3::x(),
                rayleigh_range: f64::INFINITY,
                ellipticity: 0.0,
            },
        ));
        let atom = app
            .world_mut()
            .spawn((
                Position::default(),
                Velocity {
                    vel: Vector3::zeros(),
                },
                Force::default(),
                Mass { value: 88.0 },
                Strontium88_461,
                Atom,
                NewlyCreated,
            ))
            .id();
        (app, atom)
    }

    fn photons(app: &App, atom: Entity) -> u64 {
        app.world()
            .get::<ActualPhotonsScatteredVector<Strontium88_461, N>>(atom)
            .unwrap()
            .calculate_total_scattered()
    }

    fn force(app: &App, atom: Entity) -> Vector3<f64> {
        app.world().get::<Force>(atom).unwrap().force
    }

    fn status(app: &App, atom: Entity) -> bool {
        app.world()
            .get::<TransitionStatus<Strontium88_461>>(atom)
            .unwrap()
            .enabled
    }

    /// An atom scatters light until it goes dark. After that it feels no force, not even from spontaneous emission.
    #[test]
    fn test_dark_atoms_scatter_no_light() {
        for fluctuations in [
            ScatteringFluctuationsOption::On,
            ScatteringFluctuationsOption::Off,
        ] {
            let (mut app, atom) = build_simulation(fluctuations);
            for _ in 0..5 {
                app.update();
            }
            assert!(photons(&app, atom) > 0);
            assert!(force(&app, atom).x > 0.0);
            // Only spontaneous emission pushes the atom sideways.
            assert_ne!(force(&app, atom).y, 0.0);
            assert!(status(&app, atom));
            assert!(!app.world().entity(atom).contains::<Dark>());

            app.insert_resource(RepumpLoss { depump_chance: 1.0 });
            app.update();
            assert!(!status(&app, atom));
            assert!(app.world().entity(atom).contains::<Dark>());

            for _ in 0..5 {
                app.update();
                assert_eq!(photons(&app, atom), 0);
                assert_eq!(force(&app, atom), Vector3::zeros());
            }

            // Repump
            app.insert_resource(RepumpLoss { depump_chance: 0.0 });
            app.world_mut()
                .entity_mut(atom)
                .insert((TransitionStatus::<Strontium88_461>::new(true), BecameDark(false)))
                .remove::<Dark>();
            app.update();
            assert!(photons(&app, atom) > 0);
            assert!(force(&app, atom).x > 0.0);
        }
    }

    /// No photons are counted from a laser which has been removed.
    #[test]
    fn test_removed_laser_scatters_no_light() {
        for fluctuations in [
            ScatteringFluctuationsOption::On,
            ScatteringFluctuationsOption::Off,
        ] {
            let (mut app, atom) = build_simulation(fluctuations);
            for _ in 0..3 {
                app.update();
            }
            assert!(photons(&app, atom) > 0);
            let laser = app
                .world_mut()
                .query_filtered::<Entity, With<CoolingLight>>()
                .single(app.world())
                .unwrap();
            app.world_mut().despawn(laser);
            for _ in 0..3 {
                app.update();
            }
            assert_eq!(photons(&app, atom), 0);
            assert_eq!(force(&app, atom), Vector3::zeros());
        }
    }

    /// Atoms can be created with a transition disabled, for any reason.
    #[test]
    fn test_atom_created_with_transition_disabled() {
        let (mut app, atom) = build_simulation(ScatteringFluctuationsOption::On);
        app.world_mut()
            .entity_mut(atom)
            .insert(TransitionStatus::<Strontium88_461>::new(false));
        for _ in 0..5 {
            app.update();
        }
        assert!(!status(&app, atom));
        assert_eq!(photons(&app, atom), 0);
        assert_eq!(force(&app, atom), Vector3::zeros());
    }
}
