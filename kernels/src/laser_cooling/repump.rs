//! Loss of atoms into dark states, which they cannot scatter light from.

use super::photons_scattered::TotalPhotonsScattered;
use super::transition::{TransitionComponent, TransitionStatus};
use crate::per_atom::{per_atom, Random};
#[allow(unused_imports)]
use crate::real::{self, Real, Vector3, *};

cpu! {
    use crate::gpu_data::GpuData;
    use bevy::prelude::*;
}

cpu! {
    use std::marker::PhantomData;

    /// How likely atoms are to be lost into dark states of transition `T`. Inserted by `RepumpPlugin<T>`, and may be
    /// changed during a simulation.
    #[derive(Resource)]
    pub struct RepumpLoss<T> {
        /// Chance in the range 0 to 1 that an atom is depumped after scattering a photon.
        pub depump_chance: f64,
        marker: PhantomData<fn() -> T>,
    }

    impl<T> Clone for RepumpLoss<T> {
        fn clone(&self) -> Self {
            *self
        }
    }
    impl<T> Copy for RepumpLoss<T> {}

    impl<T> RepumpLoss<T> {
        /// `depump_chance`: see [RepumpLoss::depump_chance].
        pub fn new(depump_chance: f64) -> Self {
            RepumpLoss {
                depump_chance,
                marker: PhantomData,
            }
        }

        /// The natural logarithm of the chance that an atom is not depumped by one photon. Found as `ln_1p`, so that a
        /// small chance keeps its digits.
        fn log_survival_per_photon(&self) -> f64 {
            (-self.depump_chance).ln_1p()
        }

        /// The chance that an atom is not depumped after scattering a number of photons.
        pub fn survival_chance(&self, number_scattering_events: Real) -> Real {
            (number_scattering_events * self.log_survival_per_photon()).exp()
        }

        /// Randomly decides whether an atom is lost to a dark state, after scattering a number of photons.
        pub fn if_loss(&self, number_scattering_events: f64) -> bool {
            use rand::Rng;
            rand::rng().random_range(0.0..1.0) >= self.survival_chance(number_scattering_events)
        }
    }

    /// Written by hand rather than by `#[gpu_component]`, so that kernels see the logarithm of the chance of
    /// surviving one photon. `1 - depump_chance` would lose a small chance in `f32`.
    impl<T: 'static> GpuData for RepumpLoss<T> {
        fn size() -> usize {
            4
        }
        fn put(&self, out: &mut Vec<u8>) {
            out.extend_from_slice(&(self.log_survival_per_photon() as f32).to_le_bytes());
        }
        fn get(from: &mut &[u8]) -> Self {
            let (word, rest) = from.split_at(4);
            *from = rest;
            let log_survival_per_photon = f32::from_le_bytes(word.try_into().unwrap()) as f64;
            RepumpLoss::new(-log_survival_per_photon.exp_m1())
        }
    }
}

/// The form of [RepumpLoss] that kernels see, for every transition.
#[cfg(target_arch = "spirv")]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RepumpLossFields {
    /// The natural logarithm of the chance that an atom is not depumped by one photon
    log_survival_per_photon: Real,
}

/// In kernels, one struct for every transition.
#[cfg(target_arch = "spirv")]
pub type RepumpLoss<T> = <(T,) as crate::per_atom::__kernel::Always<RepumpLossFields>>::Is;

#[cfg(target_arch = "spirv")]
impl RepumpLossFields {
    /// The chance that an atom is not depumped after scattering a number of photons.
    pub fn survival_chance(&self, number_scattering_events: Real) -> Real {
        (number_scattering_events * self.log_survival_per_photon).exp()
    }
}

#[cfg(target_arch = "spirv")]
impl crate::per_atom::__kernel::Stored for RepumpLossFields {
    type As = Self;
    #[inline]
    fn unpack(s: &Self) -> Self {
        *s
    }
}

/// Checks if an atom falls into a dark state of transition `T` during the current simulation step. If it does, the
/// transition is disabled from the next step onwards.
#[per_atom]
pub fn make_atoms_dark<T: TransitionComponent>(
    repump: Res<RepumpLoss<T>>,
    random: &mut Random,
    photons: &TotalPhotonsScattered<T>,
    status: &mut TransitionStatus<T>,
) {
    if status.enabled && random.uniform() >= repump.survival_chance(photons.total) {
        status.enabled = false;
    }
}
