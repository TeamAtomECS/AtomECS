//! Calculation of laser quantities, eg intensities and indexing.

use bevy::prelude::*;

pub mod frame;
pub mod gaussian;
pub mod index;
pub mod intensity;
pub mod intensity_gradient;

pub const DEFAULT_BEAM_LIMIT: usize = 16;

/// Indicates that a laser should be included for intensity calculations.
#[derive(Component)]
#[component(storage = "SparseSet")]
pub struct RequiresIntensityCalculation;
/// Indicates that a laser should be included for intensity gradient calculations.
#[derive(Component)]
#[component(storage = "SparseSet")]
pub struct RequiresIntensityGradientCalculation;
