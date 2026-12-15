//! Calculation of laser quantities, eg intensities and indexing.

cpu! {
    use bevy::prelude::*;
}

pub mod frame;
pub mod gaussian;
#[cfg(not(target_arch = "spirv"))]
pub mod index;
pub mod intensity;
pub mod intensity_gradient;

pub const DEFAULT_BEAM_LIMIT: usize = 16;

/// Indicates that a laser should be included for intensity calculations.
#[cfg_attr(not(target_arch = "spirv"), derive(Component))]
#[cfg_attr(not(target_arch = "spirv"), component(storage = "SparseSet"))]
pub struct RequiresIntensityCalculation;
/// Indicates that a laser should be included for intensity gradient calculations.
#[cfg_attr(not(target_arch = "spirv"), derive(Component))]
#[cfg_attr(not(target_arch = "spirv"), component(storage = "SparseSet"))]
pub struct RequiresIntensityGradientCalculation;
