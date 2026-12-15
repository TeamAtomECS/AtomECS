//! Mathematical and physical constants.

/// Reduced plank constant in SI units
pub const HBAR: f64 = 1.0545718e-34;

/// Gravitational acceleration in SI units
pub const GC: f64 = 9.80665;

/// Mathematical constant exp(1)
pub const EXP: f64 = core::f64::consts::E;

/// Mathematica constant pi
pub const PI: f64 = core::f64::consts::PI;

// The Bohr magneton, defined in SI units of Joules/Tesla.
pub const BOHRMAG: f64 = 9.274e-24;

/// Boltzmann constant in SI units
pub const BOLTZCONST: f64 = 1.38e-23;

/// The value of 1 Atomic Mass Unit (amu) in SI units of kg.
pub const AMU: f64 = 1.6605e-27;

/// Speed of light in SI units of m/s
pub const C: f64 = 299_792_458.0;

/// Sqrt of 2
pub const SQRT2: f64 = core::f64::consts::SQRT_2;

/// The same constants as [Real](crate::real::Real), in the units that physics works in: SI on the CPU, and those of
/// GPU kernels on the GPU. Per-atom functions use these.
pub mod working {
    use crate::real::{unit::*, Real};
    pub const HBAR: Real = (super::HBAR * JOULE * SECOND) as Real;
    pub const GC: Real = (super::GC * METRE / (SECOND * SECOND)) as Real;
    pub const EXP: Real = super::EXP as Real;
    pub const PI: Real = super::PI as Real;
    pub const BOHRMAG: Real = (super::BOHRMAG * JOULE / TESLA) as Real;
    pub const BOLTZCONST: Real = (super::BOLTZCONST * JOULE / KELVIN) as Real;
    pub const AMU: Real = (super::AMU * KILOGRAM) as Real;
    pub const C: Real = (super::C * METRE / SECOND) as Real;
    pub const SQRT2: Real = super::SQRT2 as Real;
}
