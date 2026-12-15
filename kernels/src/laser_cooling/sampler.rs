//! Calculation of the total detuning for specific atoms and CoolingLight entities

use crate::laser_cooling::doppler::DopplerShiftSampler;
use crate::per_atom::{per_atom, Linked, PerOther};
use super::transition::TransitionComponent;
use super::zeeman::ZeemanShiftSampler;
use super::CoolingLight;
use crate::constant;
use crate::laser::index::LaserIndex;
use bevy::prelude::*;
use std::f64;
use std::marker::PhantomData;
extern crate nalgebra;

/// Represents total detuning of the atom's transition with respect to each beam
#[derive(Clone, Copy)]
pub struct LaserDetuningSampler<T>
where
    T: TransitionComponent,
{
    /// Laser detuning of the sigma plus transition with respect to laser beam, in SI units of rad/s
    pub detuning_sigma_plus: f64,
    /// Laser detuning of the sigma minus transition with respect to laser beam, in SI units of rad/s
    pub detuning_sigma_minus: f64,
    /// Laser detuning of the pi transition with respect to laser beam, in SI units of rad/s
    pub detuning_pi: f64,
    phantom: PhantomData<T>,
}

impl<T> Default for LaserDetuningSampler<T>
where
    T: TransitionComponent,
{
    fn default() -> Self {
        LaserDetuningSampler {
            detuning_sigma_plus: f64::NAN,
            detuning_sigma_minus: f64::NAN,
            detuning_pi: f64::NAN,
            phantom: PhantomData,
        }
    }
}

impl<T: TransitionComponent> PerOther for LaserDetuningSampler<T> {
    type Index = LaserIndex;
}

/// Component that holds a [LaserDetuningSampler] for each laser.
pub type LaserDetuningSamplers<T, const N: usize> = Linked<LaserDetuningSampler<T>, N>;

/// Calculates the total laser detuning for each atom with respect to each [CoolingLight].
#[per_atom(filter = With<T>)]
pub fn calculate_laser_detuning<T: TransitionComponent>(
    #[other] cooling: &CoolingLight,
    #[linked] doppler: &DopplerShiftSampler,
    zeeman: &ZeemanShiftSampler<T>,
    #[linked] detuning: &mut LaserDetuningSampler<T>,
) {
    let without_zeeman = 2.0 * constant::PI * (constant::C / cooling.wavelength - T::frequency())
        - doppler.doppler_shift;

    detuning.detuning_sigma_plus = without_zeeman - zeeman.sigma_plus;
    detuning.detuning_sigma_minus = without_zeeman - zeeman.sigma_minus;
    detuning.detuning_pi = without_zeeman - zeeman.sigma_pi;
}

#[cfg(test)]
pub mod tests {
    use crate::atom::Atom;
    use crate::integrator::AtomECSBatchStrategy;
    use crate::laser_cooling::doppler::DopplerShiftSamplers;
    use super::*;
    use crate::{
        laser_cooling::{doppler::DopplerShiftSampler, transition::AtomicTransition},
        species::Strontium88_461,
    };
    use assert_approx_eq::assert_approx_eq;

    #[test]
    fn test_calculate_laser_detuning_system() {
        let mut app = App::new();
        app.insert_resource(AtomECSBatchStrategy::default());
        let wavelength = constant::C / Strontium88_461::frequency();
        app.world_mut()
            .spawn(CoolingLight {
                polarization: 1,
                wavelength,
            })
            .insert(LaserIndex {
                index: 0,
                initiated: true,
            });

        let mut zss = ZeemanShiftSampler::<Strontium88_461>::default();
        zss.sigma_pi = 0.0;
        zss.sigma_plus = 10.0e6;
        zss.sigma_minus = -10.0e6;

        let atom1 = app
            .world_mut()
            .spawn(DopplerShiftSamplers {
                contents: [DopplerShiftSampler {
                    doppler_shift: 10.0e6, //rad/s
                }; 1],
            })
            .insert(Atom)
            .insert(Strontium88_461)
            .insert(zss)
            .insert(LaserDetuningSamplers::<Strontium88_461, 1> {
                contents: [LaserDetuningSampler::default(); 1],
            })
            .id();

        app.add_systems(Update, calculate_laser_detuning::<1, Strontium88_461>);
        app.update();

        assert_approx_eq!(
            app.world()
                .entity(atom1)
                .get::<LaserDetuningSamplers<Strontium88_461, 1>>()
                .expect("entity not found")
                .contents[0]
                .detuning_sigma_plus,
            -10.0e6 - 10.0e6,
            1e-2_f64
        );

        assert_approx_eq!(
            app.world()
                .entity(atom1)
                .get::<LaserDetuningSamplers<Strontium88_461, 1>>()
                .expect("entity not found")
                .contents[0]
                .detuning_sigma_minus,
            -10.0e6 + 10.0e6,
            1e-2_f64
        );
        assert_approx_eq!(
            app.world()
                .entity(atom1)
                .get::<LaserDetuningSamplers<Strontium88_461, 1>>()
                .expect("entity not found")
                .contents[0]
                .detuning_pi,
            -10.0e6,
            1e-2_f64
        );
    }
}
