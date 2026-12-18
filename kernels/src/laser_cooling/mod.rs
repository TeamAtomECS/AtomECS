//! Calculates optical scattering forces.

use crate::constant::working as constant;
use crate::per_atom::gpu_component;
#[allow(unused_imports)]
use crate::real::{self, *, Real, Vector3};

cpu! {
    use crate::ramp::Lerp;
    use bevy::prelude::*;
    use serde::{Deserialize, Serialize};
    use transition::AtomicTransition;
}

pub mod doppler;
pub mod force;
mod kernels;
pub mod photons_scattered;
pub mod rate;
pub mod repump;
pub mod sampler;
pub mod transition;
pub mod twolevel;
pub mod zeeman;

/// A component representing light properties used for laser cooling.
///
/// Holds information about polarization and wavelength
/// and works as a marker for all laser cooling processes.
#[gpu_component]
#[derive(Deserialize, Serialize, Clone, Copy, Component)]
#[component(storage = "SparseSet")]
pub struct CoolingLight {
    /// Polarisation of the laser light, 1 for +, -1 for -,
    ///
    /// Note that the polarization is defined by the quantization vector (e.g. magnetic field)
    /// and not (always) in direction of the wavevector. Look at the given examples of 3D-MOT
    /// simulations to see a working example if unsure.
    ///
    /// Currently this is an integer value since every partial polarization can be expressed
    /// as a superposition of fully polarized beams. It  is possible that this will be
    /// changed to a non-integer value in the future.
    pub polarization: i32,

    /// wavelength of the laser light, in SI units of m.
    #[gpu(unit = METRE)]
    pub wavelength: Real,
}
impl CoolingLight {
    /// Wavenumber of the cooling light, in units of 2pi inverse metres.
    pub fn wavenumber(&self) -> Real {
        2.0 * constant::PI / self.wavelength
    }
}

cpu! {
    impl Lerp<CoolingLight> for CoolingLight {
        fn lerp(&self, b: &CoolingLight, amount: f64) -> Self {
            CoolingLight {
                polarization: self.polarization,
                wavelength: self.wavelength - (self.wavelength - b.wavelength) * amount,
            }
        }
    }
    impl CoolingLight {
        /// Frequency of the cooling light in units of Hz
        pub fn frequency(&self) -> f64 {
            constant::C / self.wavelength
        }


        /// Creates a `CoolingLight` component from the desired atomic species.
        ///
        /// # Arguments
        ///
        /// * `<T>`: The atomic transition to take the base wavelength from.
        ///
        /// * `detuning`: Detuning of the laser from transition in units of MHz
        ///
        /// * `polarization`: Polarization of the cooling beam.
        pub fn for_transition<T>(detuning: f64, polarization: i32) -> Self
        where
            T: AtomicTransition,
        {
            let freq = T::frequency() + detuning * 1.0e6;
            CoolingLight {
                wavelength: constant::C / freq,
                polarization,
            }
        }
    }
}
