//! Calculation and initialization of laser quantities, eg intensities and indexing.

pub(crate) mod cache;
pub mod frame;
pub mod gaussian;
pub mod index;
pub mod intensity;
pub mod intensity_gradient;

use crate::atom::Atom;
use crate::schedule::configure_simulation_sets;
use bevy::prelude::*;

pub const DEFAULT_BEAM_LIMIT: usize = 16;

/// Indicates that a laser should be included for intensity calculations.
#[derive(Component)]
#[component(storage = "SparseSet")]
pub struct RequiresIntensityCalculation;
/// Indicates that a laser should be included for intensity gradient calculations.
#[derive(Component)]
#[component(storage = "SparseSet")]
pub struct RequiresIntensityGradientCalculation;

/// This plugin provides basic functionality for laser beams, such as calculating laser intensity.
///
/// See [crate::laser] for more information.
///
/// # Generic Arguments
///
/// * `N`: The maximum number of laser beams to configure the simulation for.
pub struct LaserPlugin<const N: usize>;
impl<const N: usize> Plugin for LaserPlugin<N> {
    fn build(&self, app: &mut App) {
        configure_simulation_sets(app);
        app.add_systems(Update,
            (
                index::index_lasers::<N>
                    .in_set(LaserSystemsSet::SamplersReady)
                    .in_set(LaserSystemsSet::IndexLasers),
                intensity::initialise_laser_intensity_samplers::<N>
                    .in_set(LaserSystemsSet::SamplersReady),
                intensity::sample_laser_intensities::<N, RequiresIntensityCalculation>
                    .after(LaserSystemsSet::SamplersReady),
                intensity_gradient::sample_gaussian_laser_intensity_gradient::<
                    N,
                    RequiresIntensityGradientCalculation,
                >
                    .after(LaserSystemsSet::SamplersReady),
            )
                .in_set(LaserSystemsSet::Set),
        );
        // Every atom samples the intensity of each beam at its position.
        app.register_required_components_with::<Atom, intensity::LaserIntensitySamplers<N>>(|| {
            intensity::LaserIntensitySamplers {
                contents: [intensity::LaserIntensitySampler::default(); N],
            }
        });
        app.register_required_components_with::<Atom, intensity_gradient::LaserIntensityGradientSamplers<N>>(
            || intensity_gradient::LaserIntensityGradientSamplers {
                contents: [intensity_gradient::LaserIntensityGradientSampler::default(); N],
            },
        );
    }
}

#[derive(PartialEq, Clone, Hash, Debug, Eq, SystemSet)]
pub enum LaserSystemsSet {
    Set,
    SamplersReady,
    IndexLasers,
}

pub mod tests {
    #[allow(unused_imports)]
    use super::*;

    /// Test samplers are added to [NewlyCreated] entities.
    #[test]
    fn test_components_added_to_new_atoms() {
        use crate::{
            integrator::AtomECSBatchStrategy,
            laser::{
                intensity::LaserIntensitySamplers,
                intensity_gradient::LaserIntensityGradientSamplers,
            },
        };
        const LASER_SIZE: usize = 4;

        let mut app = App::new();
        app.insert_resource(AtomECSBatchStrategy::default());
        app.add_plugins(LaserPlugin::<LASER_SIZE>);

        let test_entity = app.world_mut().spawn(Atom).id();
        assert!(app
            .world()
            .entity(test_entity)
            .contains::<LaserIntensitySamplers<LASER_SIZE>>());
        assert!(app
            .world()
            .entity(test_entity)
            .contains::<LaserIntensityGradientSamplers<LASER_SIZE>>());
    }
}
