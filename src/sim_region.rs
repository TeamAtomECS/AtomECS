//! Support for volumes to define simulation regions.
//!
//! This module tests entities to see if they should be deleted, based on their
//! position compared to any defined simulation volumes.

use crate::atom::Atom;
use crate::clear::clear_values;
use crate::destructor::DestroyAtomsPlugin;
use crate::integrator::AtomECSBatchStrategy;
use crate::schedule::{configure_simulation_sets, SimulationSet};
use crate::shapes::{Cuboid, Cylinder, Sphere, Volume};
pub use atomecs_kernels::sim_region::*;
use bevy::prelude::*;

/// True if there is a simulation volume of this shape. Lets the GPU backend skip a sync when there is none.
fn any_volume<T: Volume + Component>(
    volumes: Query<(), (With<T>, With<SimulationVolume>)>,
) -> bool {
    !volumes.is_empty()
}

/// Notes whether any simulation volume is inclusive, for [request_removal_outside_region].
fn update_simulation_volumes(
    volumes: Query<&SimulationVolume>,
    mut state: ResMut<WorldSimulationVolumeState>,
) {
    let an_inclusive_volume_exists = volumes.iter().any(|v| v.is_inclusive());
    if state.an_inclusive_volume_exists != an_inclusive_volume_exists {
        state.an_inclusive_volume_exists = an_inclusive_volume_exists;
    }
}

#[derive(PartialEq, Clone, Hash, Debug, Eq, SystemSet)]
pub enum SimRegionSet {
    Set,
    RegionTestVolume,
}

/// This plugin implements simulation bounds, and the removal of atoms which leave them.
///
/// See also [crate::sim_region]
#[derive(Default)]
pub struct SimulationRegionPlugin;
impl Plugin for SimulationRegionPlugin {
    fn build(&self, app: &mut App) {
        // Atoms outside the region only have their `RemovalRequested` flag raised. Removing them is left to the one
        // plugin that removes atoms.
        assert!(
            app.is_plugin_added::<DestroyAtomsPlugin>(),
            "add DestroyAtomsPlugin before SimulationRegionPlugin: it removes the atoms that leave the region"
        );
        configure_simulation_sets(app);
        app.configure_sets(
            Update,
            SimRegionSet::RegionTestVolume
                // The result does not depend on the order in which volumes are tested.
                .ambiguous_with(SimRegionSet::RegionTestVolume),
        );
        app.add_systems(
            Update,
            (
                // Without volumes, nothing is tested, and no atom is removed.
                clear_values::<RegionTest>
                    .before(SimRegionSet::RegionTestVolume)
                    .run_if(any_with_component::<SimulationVolume>),
                perform_region_tests::<Sphere>
                    .in_set(SimRegionSet::RegionTestVolume)
                    .run_if(any_volume::<Sphere>),
                perform_region_tests::<Cuboid>
                    .in_set(SimRegionSet::RegionTestVolume)
                    .run_if(any_volume::<Cuboid>),
                perform_region_tests::<Cylinder>
                    .in_set(SimRegionSet::RegionTestVolume)
                    .run_if(any_volume::<Cylinder>),
                update_simulation_volumes.before(request_removal_outside_region),
                request_removal_outside_region
                    .after(SimRegionSet::RegionTestVolume)
                    .before(SimulationSet::Cleanup)
                    .run_if(any_with_component::<SimulationVolume>),
            )
                // Only positions are needed, so the tests may overlap with the calculation of forces.
                .after(SimulationSet::Initialise)
                .in_set(SimRegionSet::Set),
        );
        // Every atom is tested against the simulation volumes.
        app.register_required_components::<Atom, RegionTest>();
        app.init_resource::<WorldSimulationVolumeState>();
        app.init_resource::<AtomECSBatchStrategy>();
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::atom::Position;
    use nalgebra::Vector3;
    use rand::Rng;

    #[test]
    fn test_clear_region_tests_system() {
        let mut app = App::new();
        app.add_plugins((DestroyAtomsPlugin, SimulationRegionPlugin));
        // Far outside the volume, so not removed, but tested.
        let tester = app
            .world_mut()
            .spawn((
                Atom,
                Position {
                    pos: Vector3::new(10.0, 0.0, 0.0),
                },
                RegionTest {
                    within_inclusive: true,
                    within_exclusive: false,
                },
            ))
            .id();
        app.world_mut().spawn((
            Position::default(),
            Sphere { radius: 1.0 },
            SimulationVolume {
                volume_type: VolumeType::Exclusive,
            },
        ));
        app.update();
        let test = app.world().entity(tester).get::<RegionTest>().unwrap();
        assert!(!test.within_inclusive && !test.within_exclusive);
    }

    /// Spawns 100 atoms at random positions about a volume of shape `shape`, tests them, and checks the result of
    /// each against `contains`.
    fn check_contains(shape: impl Component + Volume, contains: impl Fn(Vector3<f64>) -> bool) {
        let mut rng = rand::rng();
        let mut app = App::new();
        let origin = Vector3::new(1.0, 1.0, 1.0);
        app.world_mut().spawn((
            Position { pos: origin },
            shape,
            SimulationVolume {
                volume_type: VolumeType::Inclusive,
            },
        ));
        let mut tests = Vec::<(Entity, bool)>::new();
        for _ in 0..100 {
            let pos = Vector3::new(
                rng.random_range(-2.0..2.0),
                rng.random_range(-2.0..2.0),
                rng.random_range(-2.0..2.0),
            );
            let entity = app
                .world_mut()
                .spawn((Atom, RegionTest::default(), Position { pos }))
                .id();
            tests.push((entity, contains(pos - origin)));
        }
        app.add_systems(
            Update,
            (
                perform_region_tests::<Sphere>,
                perform_region_tests::<Cuboid>,
            ),
        );
        app.init_resource::<AtomECSBatchStrategy>();
        app.update();
        for (entity, inside) in tests {
            let test = app.world().entity(entity).get::<RegionTest>().unwrap();
            assert_eq!(test.within_inclusive, inside);
            assert!(!test.within_exclusive);
        }
    }

    #[test]
    fn test_sphere_contains() {
        check_contains(Sphere { radius: 1.0 }, |delta| delta.norm_squared() < 1.0);
    }

    #[test]
    fn test_cuboid_contains() {
        let half_width = Vector3::new(0.2, 0.3, 0.1);
        check_contains(Cuboid { half_width }, |delta| {
            delta[0].abs() < half_width[0]
                && delta[1].abs() < half_width[1]
                && delta[2].abs() < half_width[2]
        });
    }

    /// Only [DestroyAtomsPlugin] removes atoms, so the region needs it.
    #[test]
    #[should_panic(expected = "add DestroyAtomsPlugin before SimulationRegionPlugin")]
    fn test_region_needs_destroy_atoms_plugin() {
        App::new().add_plugins(SimulationRegionPlugin);
    }

    #[test]
    fn test_region_tests_are_added() {
        let mut app = App::new();
        app.add_plugins((DestroyAtomsPlugin, SimulationRegionPlugin));
        let sampler_entity = app.world_mut().spawn(Atom).id();
        assert!(app.world().entity(sampler_entity).contains::<RegionTest>());
    }

    /// Atoms are removed if outside every inclusive volume, or inside an exclusive one, including in their first step.
    #[test]
    fn test_atoms_outside_region_are_removed() {
        let mut app = App::new();
        app.add_plugins((DestroyAtomsPlugin, SimulationRegionPlugin));
        app.world_mut().spawn((
            Position::default(),
            Sphere { radius: 1.0 },
            SimulationVolume {
                volume_type: VolumeType::Inclusive,
            },
        ));
        app.world_mut().spawn((
            Position {
                pos: Vector3::new(0.5, 0.0, 0.0),
            },
            Sphere { radius: 0.1 },
            SimulationVolume {
                volume_type: VolumeType::Exclusive,
            },
        ));
        let mut atom_at = |x: f64| {
            app.world_mut()
                .spawn((
                    Atom,
                    Position {
                        pos: Vector3::new(x, 0.0, 0.0),
                    },
                ))
                .id()
        };
        let (inside, outside, excluded) = (atom_at(0.0), atom_at(2.0), atom_at(0.5));
        app.update();
        assert!(app.world().get_entity(inside).is_ok());
        assert!(app.world().get_entity(outside).is_err());
        assert!(app.world().get_entity(excluded).is_err());
    }

    /// With only exclusive volumes, atoms outside them stay.
    #[test]
    fn test_atoms_stay_without_inclusive_volumes() {
        let mut app = App::new();
        app.add_plugins((DestroyAtomsPlugin, SimulationRegionPlugin));
        app.world_mut().spawn((
            Position::default(),
            Sphere { radius: 1.0 },
            SimulationVolume {
                volume_type: VolumeType::Exclusive,
            },
        ));
        let atom = app
            .world_mut()
            .spawn((
                Atom,
                Position {
                    pos: Vector3::new(2.0, 0.0, 0.0),
                },
            ))
            .id();
        app.update();
        assert!(app.world().get_entity(atom).is_ok());
    }
}
