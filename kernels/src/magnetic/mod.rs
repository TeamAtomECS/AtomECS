//! Magnetic fields, and their force on atoms.

use crate::per_atom::{gpu_component, per_atom};
#[allow(unused_imports)]
use crate::real::{self, *, Real, Vector3};

cpu! {
    use bevy::prelude::*;
    use std::fmt;
}

pub mod analytic;
pub mod force;
pub mod quadrupole;
pub mod uniform;

/// A component that stores the magnetic field at an entity's location.
#[gpu_component]
#[derive(Copy, Clone, Component)]
pub struct MagneticFieldSampler {
    /// Vector representing the magnetic field components along x,y,z in units of Tesla.
    #[gpu(unit = TESLA)]
    pub field: Vector3,

    /// Magnitude of the magnetic field in units of Tesla
    #[gpu(unit = TESLA)]
    pub magnitude: Real,

    /// Local gradient of the magnitude of the magnetic field in T/m
    #[gpu(unit = TESLA / METRE)]
    pub gradient: Vector3,

    ///Local jacobian of magnetic field
    #[gpu(unit = TESLA / METRE)]
    pub jacobian: Matrix3,
}
cpu! {
    impl MagneticFieldSampler {
        pub fn tesla(b_field: Vector3) -> Self {
            MagneticFieldSampler {
                field: b_field,
                magnitude: b_field.norm(),
                gradient: Vector3::new(0.0, 0.0, 0.0),
                jacobian: Matrix3::zeros(),
            }
        }
    }
    impl fmt::Display for MagneticFieldSampler {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(
                f,
                "({:?},{:?},{:?})",
                self.field[0], self.field[1], self.field[2]
            )
        }
    }

    impl Default for MagneticFieldSampler {
        fn default() -> Self {
            MagneticFieldSampler {
                field: Vector3::new(0.0, 0.0, 0.0),
                magnitude: 0.0,
                gradient: Vector3::new(0.0, 0.0, 0.0),
                jacobian: Matrix3::zeros(),
            }
        }
    }
}

/// System that clears the magnetic field samplers each frame.
#[per_atom]
pub fn clear_magnetic_field_sampler(sampler: &mut MagneticFieldSampler) {
    sampler.field = Vector3::zeros();
    sampler.magnitude = 0.0;
    sampler.gradient = Vector3::zeros();
    sampler.jacobian = Matrix3::zeros();
}

/// System that calculates the magnitude of the magnetic field.
///
/// The magnetic field magnitude is frequently used, so it makes sense to calculate it once and cache the result.
/// This system runs after all other magnetic field systems.
#[per_atom]
pub fn calculate_magnetic_field_magnitude(sampler: &mut MagneticFieldSampler) {
    sampler.magnitude = sampler.field.norm();
    if sampler.magnitude.is_nan() {
        sampler.magnitude = 0.0;
    }
}

/// Calculates the gradient of the magnitude of the magnetic field.
#[per_atom]
pub fn calculate_magnetic_field_magnitude_gradient(sampler: &mut MagneticFieldSampler) {
    let component = |i| (1.0 / (sampler.magnitude)) * (sampler.field.dot(&sampler.jacobian.column(i)));
    sampler.gradient = Vector3::new(component(0), component(1), component(2));
}
