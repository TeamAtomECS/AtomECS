//! Calculations of the Doppler shift.
use super::CoolingLight;
use crate::atom::Velocity;
use crate::laser::gaussian::GaussianBeam;
use crate::per_atom::{gpu_component, per_atom};
#[allow(unused_imports)]
use crate::real::{self, *, Real, Vector3};

cpu! {
    use crate::laser::index::LaserIndex;
    use crate::per_atom::{Linked, PerOther};
    use serde::Serialize;
}

/// Represents the Dopplershift of the atom with respect to each beam due to the atom velocity
#[gpu_component]
#[derive(Clone, Copy, Serialize)]
pub struct DopplerShiftSampler {
    /// detuning value in rad/s
    #[gpu(unit = 1.0 / SECOND)]
    pub doppler_shift: Real,
}

cpu! {
    impl Default for DopplerShiftSampler {
        fn default() -> Self {
            DopplerShiftSampler {
                // Doppler shift with respect to laser beam, in SI units of rad/s.
                doppler_shift: f64::NAN,
            }
        }
    }

    impl PerOther for DopplerShiftSampler {
        type Index = LaserIndex;
    }
}

/// This system calculates the Doppler shift for each atom in each cooling beam.
///
/// The result is stored in `DopplerShiftSamplers`
#[per_atom]
pub fn calculate_doppler_shift(
    #[other] cooling: &CoolingLight,
    #[other] gaussian: &GaussianBeam,
    velocity: &Velocity,
    #[linked] sampler: &mut DopplerShiftSampler,
) {
    sampler.doppler_shift = velocity
        .vel
        .dot(&(gaussian.direction.normalize() * cooling.wavenumber()));
}

cpu! {
    /// Component that holds a list of [DopplerShiftSampler]s
    ///
    /// Each list entry corresponds to the detuning with respect to a [CoolingLight] entity
    /// and indexed via their [LaserIndex].
    pub type DopplerShiftSamplers<const N: usize> = Linked<DopplerShiftSampler, N>;
}

#[cfg(test)]
pub mod tests {
    use bevy::prelude::*;

    use crate::atom::Atom;
    use crate::integrator::AtomECSBatchStrategy;
    use super::*;
    use crate::constant::PI;
    use crate::laser::gaussian;
    use crate::laser_cooling::CoolingLight;
    use assert_approx_eq::assert_approx_eq;
    use nalgebra::Vector3;

    #[test]
    fn test_calculate_doppler_shift_system() {
        let mut app = App::new();
        app.insert_resource(AtomECSBatchStrategy::default());

        let wavelength = 780e-9;
        app.world_mut()
            .spawn(CoolingLight {
                polarization: 1,
                wavelength,
            })
            .insert(LaserIndex {
                index: 0,
                initiated: true,
            })
            .insert(GaussianBeam {
                direction: Vector3::new(1.0, 0.0, 0.0),
                intersection: Vector3::new(0.0, 0.0, 0.0),
                e_radius: 2.0,
                power: 1.0,
                rayleigh_range: gaussian::calculate_rayleigh_range(&wavelength, &2.0),
                ellipticity: 0.0,
            });

        let atom_velocity = 100.0;
        let sampler1 = app
            .world_mut()
            .spawn(Velocity {
                vel: Vector3::new(atom_velocity, 0.0, 0.0),
            })
            .insert(Atom)
            .insert(DopplerShiftSamplers {
                contents: [DopplerShiftSampler::default(); 1],
            })
            .id();

        app.add_systems(Update, calculate_doppler_shift::<1>);
        app.update();

        assert_approx_eq!(
            app.world()
                .entity(sampler1)
                .get::<DopplerShiftSamplers<1>>()
                .expect("entity not found")
                .contents[0]
                .doppler_shift,
            2.0 * PI / wavelength * atom_velocity,
            1e-5_f64
        );
    }
}
