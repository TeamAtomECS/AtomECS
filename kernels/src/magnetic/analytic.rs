//! Support for analytically defined fields.

use super::MagneticFieldSampler;
use crate::atom::Position;
use crate::per_atom::per_atom;
#[allow(unused_imports)]
use crate::real::{self, *, Real, Vector3};

cpu! {
    use bevy::prelude::*;
}

/// A magnetic field given by a formula.
pub trait AnalyticField {
    /// Calculates the magnetic field.
    ///
    /// # Arguments
    ///
    /// `origin`: position of the centre of the field, m
    ///
    /// `field_point`: position at which to calculate the field, m
    fn get_field(&self, origin: Vector3, field_point: Vector3) -> Vector3;

    /// Calculates the exact Jacobian of the field, if it has a simple form. Element `(i, j)` is `dB_i / dx_j`, in T/m.
    ///
    /// Returns `None` by default. The Jacobian is then found numerically by [numerical_jacobian].
    ///
    /// Arguments are those of [AnalyticField::get_field].
    fn get_jacobian(
        &self,
        _origin: Vector3,
        _field_point: Vector3,
    ) -> Option<Matrix3> {
        None
    }
}

/// Finds the Jacobian of a field from the difference in field a distance `step` (in m) either side of `field_point`.
///
/// The result is only correct if the field's gradient is nearly constant over `step`.
pub fn numerical_jacobian(
    field: &impl AnalyticField,
    origin: Vector3,
    field_point: Vector3,
    step: Real,
) -> Matrix3 {
    let mut jacobian = Matrix3::zeros();
    for i in 0..3 {
        // Not `field_point[i] += step`, which GPU kernels cannot do for a variable `i`.
        let dr = Matrix3::identity().column(i) * step;
        let pos_plus_dr = field_point + dr;
        let pos_minus_dr = field_point - dr;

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
/// In a `const`, so that no `f64` reaches GPU kernels.
const NANOMETRE: Real = (1.0e-9 * unit::METRE) as Real;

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
    // Positions are fixed point on the GPU.
    #[allow(clippy::useless_conversion)]
    let (origin, position) = (Vector3::from(origin.pos), Vector3::from(position.pos));
    sampler.field += field.get_field(origin, position);
    sampler.jacobian += field.get_jacobian(origin, position).unwrap_or_else(|| {
        let step = GRADIENT_STEP_NM as Real * NANOMETRE;
        numerical_jacobian(field, origin, position, step)
    });
}
