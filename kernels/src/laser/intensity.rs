//! Calculate the intensity of laser beams

use super::frame::Frame;
use super::gaussian::{get_gaussian_beam_intensity, CircularMask, GaussianBeam};
use crate::atom::Position;
use crate::per_atom::{gpu_component, per_atom};
#[allow(unused_imports)]
use crate::real::{self, *, Real, Vector3};

cpu! {
    use crate::laser::index::LaserIndex;
    use crate::per_atom::{Linked, PerOther};
    use bevy::prelude::*;
    use serde::Serialize;
}

/// Represents the laser intensity at the position of the atom with respect to a certain laser beam
#[gpu_component]
#[derive(Clone, Copy, Serialize)]
pub struct LaserIntensitySampler {
    /// Intensity in SI units of W/m^2
    #[gpu(unit = WATT / (METRE * METRE))]
    pub intensity: Real,
}

cpu! {
    impl Default for LaserIntensitySampler {
        fn default() -> Self {
            LaserIntensitySampler {
                intensity: f64::NAN,
            }
        }
    }

    impl PerOther for LaserIntensitySampler {
        type Index = LaserIndex;
    }

    /// Component that holds a [LaserIntensitySampler] for each laser.
    pub type LaserIntensitySamplers<const N: usize> = Linked<LaserIntensitySampler, N>;
}

/// System that calculates the intensity of [GaussianBeam] lasers at the [Position] of each [LaserIntensitySamplers].
///
/// # Generic Arguments
///
/// * `N`: a constant `usize` corresponding to the size of the laser sampler array.
/// * `FilterT`: a component type used to filter which beams intensity will be calculated for, e.g. `CoolingLight`.
#[per_atom(other_filter = With<FilterT>)]
pub fn sample_laser_intensities<FilterT: Component>(
    #[other] gaussian: &GaussianBeam,
    #[other] mask: Option<CircularMask>,
    #[other] frame: Option<Frame>,
    position: &Position,
    #[linked] sampler: &mut LaserIntensitySampler,
) {
    sampler.intensity = get_gaussian_beam_intensity(gaussian, position, mask, frame);
}

#[cfg(test)]
pub mod tests {

    use crate::atom::Atom;
    use crate::integrator::AtomECSBatchStrategy;
    use super::*;
    use crate::laser::gaussian;
    use crate::laser::index::LaserIndex;
    use assert_approx_eq::assert_approx_eq;
    use nalgebra::Vector3;

    #[derive(Component)]
    struct TestComp;

    /// Tests the correct sampling of laser intensities.
    #[test]
    fn test_sample_laser_intensity_system() {
        let mut app = App::new();
        app.insert_resource(AtomECSBatchStrategy::default());

        app.world_mut()
            .spawn(LaserIndex {
                index: 0,
                initiated: true,
            })
            .insert(TestComp)
            .insert(GaussianBeam {
                direction: Vector3::new(1.0, 0.0, 0.0),
                intersection: Vector3::new(0.0, 0.0, 0.0),
                e_radius: 2.0,
                power: 1.0,
                rayleigh_range: gaussian::calculate_rayleigh_range(&461.0e-9, &2.0),
                ellipticity: 0.0,
            });

        let atom1 = app
            .world_mut()
            .spawn(Position { pos: Vector3::y() })
            .insert(Atom)
            .insert(LaserIntensitySamplers {
                contents: [LaserIntensitySampler::default(); 1],
            })
            .id();

        app.add_systems(Update, sample_laser_intensities::<1, TestComp>);
        app.update();

        let actual_intensity = gaussian::get_gaussian_beam_intensity(
            &GaussianBeam {
                direction: Vector3::new(1.0, 0.0, 0.0),
                intersection: Vector3::new(0.0, 0.0, 0.0),
                e_radius: 2.0,
                power: 1.0,
                rayleigh_range: gaussian::calculate_rayleigh_range(&461.0e-9, &2.0),
                ellipticity: 0.0,
            },
            &Position { pos: Vector3::y() },
            None,
            None,
        );

        assert_approx_eq!(
            app.world()
                .entity(atom1)
                .get::<LaserIntensitySamplers::<1>>()
                .expect("entity not found")
                .contents[0]
                .intensity,
            actual_intensity,
            1e-6_f64
        );
    }
}
