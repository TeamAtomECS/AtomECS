//! Support for analytically defined fields.

use super::MagneticFieldSampler;
use crate::atom::Position;
use crate::per_atom::per_atom;
use bevy::prelude::*;
use nalgebra::{Matrix3, Vector3};

/// A magnetic field given by a formula.
pub trait AnalyticField {
    /// Calculates the magnetic field.
    ///
    /// # Arguments
    ///
    /// `origin`: position of the centre of the field, m
    ///
    /// `field_point`: position at which to calculate the field, m
    fn get_field(&self, origin: Vector3<f64>, field_point: Vector3<f64>) -> Vector3<f64>;

    /// Calculates the exact Jacobian of the field, if it has a simple form. Element `(i, j)` is `dB_i / dx_j`, in T/m.
    ///
    /// Returns `None` by default. The Jacobian is then found numerically by [numerical_jacobian].
    ///
    /// Arguments are those of [AnalyticField::get_field].
    fn get_jacobian(
        &self,
        _origin: Vector3<f64>,
        _field_point: Vector3<f64>,
    ) -> Option<Matrix3<f64>> {
        None
    }
}

/// Finds the Jacobian of a field from the difference in field a distance `step` (in m) either side of `field_point`.
///
/// The result is only correct if the field's gradient is nearly constant over `step`.
pub fn numerical_jacobian(
    field: &impl AnalyticField,
    origin: Vector3<f64>,
    field_point: Vector3<f64>,
    step: f64,
) -> Matrix3<f64> {
    let mut jacobian = Matrix3::<f64>::zeros();
    for i in 0..3 {
        let mut pos_plus_dr = field_point;
        let mut pos_minus_dr = field_point;
        pos_plus_dr[i] += step;
        pos_minus_dr[i] -= step;

        let b_plus_dr = field.get_field(origin, pos_plus_dr);
        let b_minus_dr = field.get_field(origin, pos_minus_dr);
        jacobian.set_column(i, &((b_plus_dr - b_minus_dr) / (2.0 * step)));
    }
    jacobian
}

/// Adds contributions from a given field type to the [MagneticFieldSampler] components.
///
/// `GRADIENT_STEP_NM` is the distance used to find the gradient numerically, in nanometres, for fields which do not
/// implement [AnalyticField::get_jacobian].
#[per_atom]
pub fn calculate_field_contributions<
    T: AnalyticField + Component,
    const GRADIENT_STEP_NM: u32,
>(
    #[other] field: &T,
    #[other] origin: &Position,
    position: &Position,
    sampler: &mut MagneticFieldSampler,
) {
    sampler.field += field.get_field(origin.pos, position.pos);
    sampler.jacobian += field
        .get_jacobian(origin.pos, position.pos)
        .unwrap_or_else(|| {
            let step = GRADIENT_STEP_NM as f64 * 1.0e-9;
            numerical_jacobian(field, origin.pos, position.pos, step)
        });
}
