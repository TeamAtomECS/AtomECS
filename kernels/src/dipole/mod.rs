//! Dipole forces of laser beams on atoms.

use crate::per_atom::gpu_component;
#[allow(unused_imports)]
use crate::real::{self, *, Real, Vector3};

cpu! {
    use crate::constant;
    use bevy::prelude::*;
    use serde::{Deserialize, Serialize};
}

pub mod force;

/// A component marking the entity as laser beam for dipole forces and
/// holding properties of the light
#[gpu_component]
#[derive(Deserialize, Serialize, Clone, Copy, Component)]
#[component(storage = "SparseSet")]
pub struct DipoleLight {
    ///wavelength of the laser light in SI units of m.
    #[gpu(unit = METRE)]
    pub wavelength: Real,
}

/// An atom component that represents the polarizability of the atom in a `DipoleLight` laser beam.
///
/// The force exterted on the atom is equal to:
/// `force = polarizability.prefactor * intensity_gradient`
#[gpu_component]
#[derive(Deserialize, Serialize, Clone, Copy, Component)]
#[component(storage = "SparseSet")]
pub struct Polarizability {
    /// The prefactor is a constant of proportionality that relates the intensity gradient (in W/m) to the force on the atom (in N).
    #[gpu(unit = NEWTON * METRE * METRE * METRE / WATT)]
    pub prefactor: Real,
}

cpu! {
    impl DipoleLight {
        /// Frequency of the dipole light in units of Hz
        pub fn frequency(&self) -> f64 {
            constant::C / self.wavelength
        }

        /// Wavenumber of the dipole light, in units of 2pi/m
        pub fn wavenumber(&self) -> f64 {
            2.0 * constant::PI / self.wavelength
        }
    }

    impl Polarizability {
        /// Calculate the polarizability of an atom in a dipole beam of given wavelength, detuned from a strong optical transition.
        ///
        /// The wavelengths of both transitions are in SI units of m.
        /// The linewidth of the optical transition is in SI units of Hz.
        pub fn calculate_for(
            dipole_beam_wavelength: f64,
            optical_transition_wavelength: f64,
            optical_transition_linewidth: f64,
        ) -> Polarizability {
            let transition_f = constant::C / optical_transition_wavelength;
            let dipole_f = constant::C / dipole_beam_wavelength;
            let prefactor = -3. * constant::PI * constant::C.powf(2.0)
                / (2. * (2. * constant::PI * transition_f).powf(3.0))
                * optical_transition_linewidth
                * -(1. / (transition_f - dipole_f) + 1. / (transition_f + dipole_f));
            Polarizability { prefactor }
        }
    }
}

