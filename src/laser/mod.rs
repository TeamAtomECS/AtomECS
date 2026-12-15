//! Calculation and initialization of laser quantities, eg intensities and indexing.

pub use atomecs_kernels::laser::*;

use crate::initiate::NewlyCreated;
use crate::per_atom::{others_changed, reset_linked};
use crate::schedule::configure_simulation_sets;
use bevy::prelude::*;
use index::LaserIndex;
use intensity::{LaserIntensitySampler, LaserIntensitySamplers};
use intensity_gradient::{LaserIntensityGradientSampler, LaserIntensityGradientSamplers};

/// Attaches components used for laser calculations to [NewlyCreated] entities.
fn attach_laser_components_to_newly_created_atoms<const N: usize>(
    mut commands: Commands,
    query: Query<Entity, With<NewlyCreated>>,
) {
    for ent in query.iter() {
        commands
            .entity(ent)
            .insert(LaserIntensitySamplers::<N>::default())
            .insert(LaserIntensityGradientSamplers::<N>::default());
    }
}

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
                reset_linked::<LaserIntensitySampler, N>
                    .run_if(others_changed::<LaserIndex, RequiresIntensityCalculation>)
                    .in_set(LaserSystemsSet::SamplersReady)
                    .after(LaserSystemsSet::IndexLasers),
                reset_linked::<LaserIntensityGradientSampler, N>
                    .run_if(others_changed::<LaserIndex, RequiresIntensityGradientCalculation>)
                    .in_set(LaserSystemsSet::SamplersReady)
                    .after(LaserSystemsSet::IndexLasers),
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
        app.add_systems(
            Update,
            attach_laser_components_to_newly_created_atoms::<N>
                .in_set(crate::initiate::InitiateSet::AttachToNewlyCreated),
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
        };
        const LASER_SIZE: usize = 4;

        let mut app = App::new();
        app.insert_resource(AtomECSBatchStrategy::default());
        app.add_plugins(LaserPlugin::<LASER_SIZE>);

        let test_entity = app.world_mut().spawn(NewlyCreated).id();
        app.update();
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
