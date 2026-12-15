//! Calculation of [RateCoefficients] used in the rate equation formalism of laser cooling.

use super::transition::{TransitionComponent, TransitionStatus};
use super::CoolingLight;
use crate::laser::gaussian::GaussianBeam;
use crate::laser::intensity::LaserIntensitySampler;
use crate::laser_cooling::sampler::LaserDetuningSampler;
use crate::magnetic::MagneticFieldSampler;
use crate::per_atom::{gpu_component, per_atom};
#[allow(unused_imports)]
use crate::real::{self, *, Real, Vector3};

cpu! {
    use core::marker::PhantomData;
    use crate::laser::index::LaserIndex;
    use crate::per_atom::{Linked, PerOther};
    use bevy::prelude::*;
    use serde::Serialize;
}

/// Represents the rate coefficient of the atom with respect to a specific [CoolingLight] entity, for the given transition.
#[gpu_component]
#[derive(Clone, Copy, Serialize)]
pub struct RateCoefficient<T>
where
    T: TransitionComponent,
{
    /// rate coefficient in Hz
    #[gpu(unit = 1.0 / SECOND)]
    pub rate: Real,
    phantom: PhantomData<T>,
}

cpu! {
    impl<T> Default for RateCoefficient<T>
    where
        T: TransitionComponent,
    {
        fn default() -> Self {
            RateCoefficient {
                rate: f64::NAN,
                phantom: PhantomData,
            }
        }
    }

    impl<T: TransitionComponent> PerOther for RateCoefficient<T> {
        type Index = LaserIndex;
    }

    /// Component that holds a [RateCoefficient] for each laser.
    pub type RateCoefficients<T, const N: usize> = Linked<RateCoefficient<T>, N>;
}

/// A field weaker than this, squared, has no direction.
const NO_FIELD: Real = (10.0 * f64::EPSILON * unit::TESLA * unit::TESLA) as Real;

/// Calculates the TwoLevel approach rate coefficients for all atoms for all
/// CoolingLight entities
///
/// The Rate can be calculated by: Intensity * Absorption_Cross_Section / Photon_Energy
///
/// This is also the System that currently takes care of handling the polarizations correctly.
/// The polarization is projected onto the quantization axis given by the local magnetic
/// field vector. For fully polarized CoolingLight all projection pre-factors add up to 1.
///
/// The rates are zero if the transition is disabled, see [TransitionStatus].
#[per_atom(filter = With<T>)]
pub fn calculate_rate_coefficients<T: TransitionComponent>(
    #[other] cooling: &CoolingLight,
    #[other] gaussian: &GaussianBeam,
    #[linked] detuning: &LaserDetuningSampler<T>,
    #[linked] intensity: &LaserIntensitySampler,
    bfield: &MagneticFieldSampler,
    status: &TransitionStatus<T>,
    #[linked] rate: &mut RateCoefficient<T>,
) {
    if !status.enabled {
        rate.rate = 0.0;
        return;
    }

    // A field this weak has no direction. This avoids dividing by zero.
    let costheta = if bfield.field.norm_squared() < NO_FIELD {
        0.0
    } else {
        gaussian
            .direction
            .normalize()
            .dot(&bfield.field.normalize())
    };

    let prefactor = T::rate_prefactor() * intensity.intensity;
    let gamma = T::gamma();

    let scatter1 = 0.25 * (cooling.polarization as Real * costheta + 1.).powi(2) * prefactor
        / (detuning.detuning_sigma_plus.powi(2) + (gamma / 2.0).powi(2));

    let scatter2 = 0.25 * (cooling.polarization as Real * costheta - 1.).powi(2) * prefactor
        / (detuning.detuning_sigma_minus.powi(2) + (gamma / 2.0).powi(2));

    let scatter3 = 0.5 * (1. - costheta.powi(2)) * prefactor
        / (detuning.detuning_pi.powi(2) + (gamma / 2.0).powi(2));
    rate.rate = scatter1 + scatter2 + scatter3;
}

/// The sum of the [RateCoefficient]s of all cooling lasers, for one atom.
#[gpu_component]
#[derive(Clone, Copy, Default, Serialize, Component)]
pub struct TotalRateCoefficient<T>
where
    T: TransitionComponent,
{
    /// total rate in Hz
    #[gpu(unit = 1.0 / SECOND)]
    pub rate: Real,
    phantom: PhantomData<T>,
}

/// Sets the total rate to zero, before [add_to_total_rate] adds each laser.
#[per_atom(filter = With<T>)]
pub fn clear_total_rate<T: TransitionComponent>(total: &mut TotalRateCoefficient<T>) {
    total.rate = 0.0;
}

/// Adds the rate of each cooling laser to the [TotalRateCoefficient].
#[per_atom(filter = With<T>, other_filter = With<CoolingLight>)]
pub fn add_to_total_rate<T: TransitionComponent>(
    #[linked] rate: &RateCoefficient<T>,
    total: &mut TotalRateCoefficient<T>,
) {
    total.rate += rate.rate;
}

#[cfg(test)]
pub mod tests {

    use super::*;

    use crate::laser_cooling::transition::AtomicTransition;
    use crate::species::Strontium88_461;
    use assert_approx_eq::assert_approx_eq;
    use nalgebra::{Matrix3, Vector3};

    use crate::atom::Atom;
    use crate::integrator::AtomECSBatchStrategy;
    use crate::laser::intensity::LaserIntensitySamplers;
    use crate::laser_cooling::sampler::LaserDetuningSamplers;

    const LASER_COUNT: usize = 4;

    /// Tests the correct implementation of the `RateCoefficients`
    #[test]
    fn test_calculate_rate_coefficients_system() {
        let mut app = App::new();
        app.insert_resource(AtomECSBatchStrategy::default());
        let wavelength = 461e-9;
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
                rayleigh_range: 1.0,
                ellipticity: 0.0,
            });

        let detuning = -1.0e7;
        let field = Vector3::new(0.0, 0.0, 1.0);
        let intensity = 1.0;

        let mut lds = LaserDetuningSampler::<Strontium88_461>::default();
        lds.detuning_sigma_plus = detuning;
        lds.detuning_sigma_minus = detuning;
        lds.detuning_pi = detuning;

        let atom1 = app
            .world_mut()
            .spawn(LaserDetuningSamplers {
                contents: [lds; LASER_COUNT],
            })
            .insert(LaserIntensitySamplers {
                contents: [LaserIntensitySampler { intensity }; LASER_COUNT],
            })
            .insert(Atom)
            .insert(Strontium88_461)
            .insert(MagneticFieldSampler {
                field,
                magnitude: 1.0,
                gradient: Vector3::new(0.0, 0.0, 0.0),
                jacobian: Matrix3::zeros(),
            })
            .insert(TransitionStatus::<Strontium88_461>::default())
            .insert(RateCoefficients {
                contents: [RateCoefficient::<Strontium88_461>::default(); LASER_COUNT],
            })
            .id();

        app.add_systems(Update, calculate_rate_coefficients::<LASER_COUNT, Strontium88_461>);
        app.update();

        let man_pref = Strontium88_461::rate_prefactor() * intensity;
        let scatter1 =
            0.25 * man_pref / (detuning.powf(2.0) + (Strontium88_461::gamma() / 2.).powf(2.0));
        let scatter2 =
            0.25 * man_pref / (detuning.powf(2.0) + (Strontium88_461::gamma() / 2.).powf(2.0));
        let scatter3 =
            0.5 * man_pref / (detuning.powf(2.) + (Strontium88_461::gamma() / 2.).powf(2.));

        assert_approx_eq!(
            app.world()
                .entity(atom1)
                .get::<RateCoefficients<Strontium88_461, LASER_COUNT>>()
                .expect("entity not found")
                .contents[0]
                .rate,
            scatter1 + scatter2 + scatter3,
            1e-5_f64
        );
    }

    /// Only cooling lasers count towards the total rate.
    #[test]
    fn test_total_rate() {
        let mut app = App::new();
        app.insert_resource(AtomECSBatchStrategy::default());
        for index in [0, 2] {
            app.world_mut().spawn((
                CoolingLight {
                    polarization: 1,
                    wavelength: 461e-9,
                },
                LaserIndex {
                    index,
                    initiated: true,
                },
            ));
        }
        app.world_mut().spawn(LaserIndex {
            index: 1,
            initiated: true,
        });

        let mut rates = RateCoefficients::<Strontium88_461, LASER_COUNT>::default();
        for (i, rate) in rates.contents.iter_mut().enumerate() {
            rate.rate = 10f64.powi(i as i32);
        }
        let atom = app
            .world_mut()
            .spawn((
                Atom,
                Strontium88_461,
                rates,
                TotalRateCoefficient::<Strontium88_461>::default(),
            ))
            .id();
        app.add_systems(
            Update,
            (
                clear_total_rate::<Strontium88_461>,
                add_to_total_rate::<LASER_COUNT, Strontium88_461>,
            )
                .chain(),
        );
        // Run twice, to check that the total is cleared between steps.
        app.update();
        app.update();
        let total = app
            .world()
            .get::<TotalRateCoefficient<Strontium88_461>>(atom)
            .unwrap();
        assert_eq!(total.rate, 101.0);
    }
}
