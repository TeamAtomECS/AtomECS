//! Loss of atoms into dark states, which they cannot scatter light from.

use super::photons_scattered::TotalPhotonsScattered;
use super::transition::{TransitionComponent, TransitionStatus};
use crate::per_atom::{gpu_component, per_atom, Random};
#[allow(unused_imports)]
use crate::real::{self, Real, Vector3, *};

cpu! {
    use crate::gpu_data::GpuData;
    use bevy::prelude::*;
}

cpu! {
    /// How likely atoms are to be lost into dark states. Inserted by `RepumpPlugin`.
    #[derive(Resource, Clone, Copy)]
    pub struct RepumpLoss {
        /// Chance in the range 0 to 1 that an atom is depumped after scattering a photon.
        pub depump_chance: f64,
    }

    impl RepumpLoss {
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
    impl GpuData for RepumpLoss {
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
            RepumpLoss {
                depump_chance: -log_survival_per_photon.exp_m1(),
            }
        }
    }
}

/// The form of [RepumpLoss] that kernels see.
#[cfg(target_arch = "spirv")]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RepumpLoss {
    /// The natural logarithm of the chance that an atom is not depumped by one photon
    log_survival_per_photon: Real,
}

#[cfg(target_arch = "spirv")]
impl RepumpLoss {
    /// The chance that an atom is not depumped after scattering a number of photons.
    pub fn survival_chance(&self, number_scattering_events: Real) -> Real {
        (number_scattering_events * self.log_survival_per_photon).exp()
    }
}

#[cfg(target_arch = "spirv")]
impl crate::per_atom::__kernel::Stored for RepumpLoss {
    type As = Self;
    #[inline]
    fn unpack(s: &Self) -> Self {
        *s
    }
}

/// Raised when a transition of the atom is disabled because the atom fell into a dark state. `RepumpPlugin` then
/// marks the atom `Dark`.
///
/// Raised by kernels, so only lowered by the CPU: to repump an atom, lower this flag as well as enabling the
/// transition and removing `Dark`.
#[gpu_component(flag)]
#[derive(Clone, Copy, Component, Default)]
pub struct BecameDark(pub bool);

/// Checks if an atom transitions into a dark state during the current simulation step.
///
/// The transition is disabled from the next step onwards, and [BecameDark] is raised.
#[per_atom]
pub fn make_atoms_dark<T: TransitionComponent>(
    repump: Res<RepumpLoss>,
    random: &mut Random,
    photons: &TotalPhotonsScattered<T>,
    status: &mut TransitionStatus<T>,
    became_dark: &mut BecameDark,
) {
    if status.enabled && random.uniform() >= repump.survival_chance(photons.total) {
        status.enabled = false;
        became_dark.0 = true;
    }
}
