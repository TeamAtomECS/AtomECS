//! Support for analytically defined fields.
//!
//! To use your own field, implement [AnalyticField] for a component, and add an [AnalyticFieldPlugin] for it.

use super::{
    grid::sample_magnetic_grids, uniform::UniformMagneticField, MagneticFieldSampler,
    MagneticSystemsSet, MagneticsPlugin, NO_STEP,
};
use crate::{atom::Position, integrator::AtomECSBatchStrategy, schedule::SimulationSet};
use bevy::prelude::*;
use nalgebra::{Matrix3, Vector3};
use std::marker::PhantomData;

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
/// `GRADIENT_STEP_NM` is described in [AnalyticFieldPlugin].
pub fn calculate_field_contributions<T, const GRADIENT_STEP_NM: u32>(
    fields_query: Query<(&Position, &T)>,
    mut samplers_query: Query<(&Position, &mut MagneticFieldSampler)>,
    batch_strategy: Res<AtomECSBatchStrategy>,
) where
    T: AnalyticField + Component,
{
    for (origin, field) in fields_query.iter() {
        samplers_query
            .par_iter_mut()
            .batching_strategy(batch_strategy.0.clone())
            .for_each(|(pos, mut sampler)| {
                sampler.field += field.get_field(origin.pos, pos.pos);
                sampler.jacobian += field
                    .get_jacobian(origin.pos, pos.pos)
                    .unwrap_or_else(|| {
                        let step = GRADIENT_STEP_NM as f64 * 1.0e-9;
                        numerical_jacobian(field, origin.pos, pos.pos, step)
                    });
            });
    }
}

/// Adds a user-defined [AnalyticField] to the simulation. Requires the [MagneticsPlugin].
///
/// The fields provided by AtomECS are already part of the [MagneticsPlugin].
///
/// # Generic Arguments
///
/// * `T`: The field.
///
/// * `GRADIENT_STEP_NM`: The distance used to find the gradient of the field numerically, in nanometres.
///   There is no default, because only you know the length scale of your field. It must be
///   much *smaller* than the distance over which the field's gradient changes, or the magnetic dipole force will be wrong.
///   10 um (`10_000`) suits fields which vary over millimetres. It is not used if the field implements
///   [AnalyticField::get_jacobian].
///
/// ```
/// # use atomecs::magnetic::{analytic::*, MagneticsPlugin};
/// # use bevy::prelude::*;
/// # use nalgebra::Vector3;
/// /// A field which increases with the square of distance along x.
/// #[derive(Component)]
/// struct Bump(f64);
/// impl AnalyticField for Bump {
///     fn get_field(&self, origin: Vector3<f64>, field_point: Vector3<f64>) -> Vector3<f64> {
///         Vector3::new(0.0, 0.0, self.0 * (field_point - origin).x.powi(2))
///     }
/// }
///
/// let mut app = App::new();
/// app.add_plugins(MagneticsPlugin);
/// app.add_plugins(AnalyticFieldPlugin::<Bump, 10_000>::default());
/// ```
pub struct AnalyticFieldPlugin<T, const GRADIENT_STEP_NM: u32>(PhantomData<T>);
impl<T, const GRADIENT_STEP_NM: u32> Default for AnalyticFieldPlugin<T, GRADIENT_STEP_NM> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

/// User-defined fields. Their order does not matter, except to rounding.
#[derive(PartialEq, Clone, Hash, Debug, Eq, SystemSet)]
struct UserFields;

impl<T, const GRADIENT_STEP_NM: u32> Plugin for AnalyticFieldPlugin<T, GRADIENT_STEP_NM>
where
    T: AnalyticField + Component,
{
    fn build(&self, app: &mut App) {
        const {
            assert!(
                GRADIENT_STEP_NM > 0,
                "GRADIENT_STEP_NM must be greater than zero"
            )
        }
        if !app.is_plugin_added::<MagneticsPlugin>() {
            panic!("This plugin requires a MagneticsPlugin to be added to the app first.");
        }
        app.configure_sets(Update, UserFields.ambiguous_with(UserFields));
        app.add_systems(
            Update,
            calculate_field_contributions::<T, GRADIENT_STEP_NM>
                .in_set(UserFields)
                .in_set(SimulationSet::SampleFields)
                .in_set(MagneticSystemsSet::SampleFields)
                // After the fields of MagneticsPlugin and of MagneticGridPlugin, if there are grids.
                .after(calculate_field_contributions::<UniformMagneticField, NO_STEP>)
                .after(sample_magnetic_grids),
        );
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::magnetic::quadrupole::{QuadrupoleField2D, QuadrupoleField3D};
    use crate::magnetic::uniform::UniformMagneticField;
    use assert_approx_eq::assert_approx_eq;
    use nalgebra::Unit;

    /// The exact Jacobians must agree with the field they belong to.
    #[test]
    fn test_exact_jacobians() {
        let origin = Vector3::new(0.01, -0.02, 0.005);
        let point = Vector3::new(-0.03, 0.01, 0.02);
        let axis = Vector3::new(1.0, 2.0, 3.0);

        fn check(field: impl AnalyticField, origin: Vector3<f64>, point: Vector3<f64>) {
            let exact = field.get_jacobian(origin, point).unwrap();
            let numerical = numerical_jacobian(&field, origin, point, 1.0e-3);
            assert!(
                (exact - numerical).amax() < 1e-12,
                "{exact} differs from {numerical}"
            );
        }
        check(QuadrupoleField3D::gauss_per_cm(15.0, axis), origin, point);
        check(
            QuadrupoleField2D::gauss_per_cm(
                15.0,
                Unit::new_normalize(axis),
                Unit::new_normalize(Vector3::new(1.0, 0.0, 0.0)),
            ),
            origin,
            point,
        );
        check(
            UniformMagneticField::gauss(Vector3::new(1.0, 2.0, 3.0)),
            origin,
            point,
        );
    }

    /// `B_z = x^3`, so the gradient found with step `h` is too large by exactly `h^2`.
    #[derive(Component)]
    struct Cubic;
    impl AnalyticField for Cubic {
        fn get_field(&self, origin: Vector3<f64>, field_point: Vector3<f64>) -> Vector3<f64> {
            Vector3::new(0.0, 0.0, (field_point - origin).x.powi(3))
        }
    }

    fn sample_cubic<const GRADIENT_STEP_NM: u32>() -> MagneticFieldSampler {
        let mut app = App::new();
        app.insert_resource(AtomECSBatchStrategy::default());
        app.insert_resource(crate::integrator::Timestep::default());
        app.insert_resource(crate::integrator::Step::default());
        app.add_plugins(MagneticsPlugin);
        app.add_plugins(AnalyticFieldPlugin::<Cubic, GRADIENT_STEP_NM>::default());
        app.world_mut().spawn((Cubic, Position::default()));
        let atom = app
            .world_mut()
            .spawn((
                Position {
                    pos: Vector3::new(0.1, 0.0, 0.0),
                },
                MagneticFieldSampler::default(),
            ))
            .id();
        // Run twice, to check that contributions are cleared between steps.
        app.update();
        app.update();
        *app.world().get::<MagneticFieldSampler>(atom).unwrap()
    }

    /// User-defined fields contribute to everything on the sampler, using the step that was asked for.
    #[test]
    fn test_analytic_field_plugin() {
        let fine = sample_cubic::<10_000>();
        assert_approx_eq!(fine.field.z, 1e-3, 1e-15);
        assert_approx_eq!(fine.magnitude, 1e-3, 1e-15);
        assert_approx_eq!(fine.jacobian[(2, 0)], 0.03, 1e-9);
        assert_approx_eq!(fine.gradient.x, 0.03, 1e-9);

        // 10 mm
        let coarse = sample_cubic::<10_000_000>();
        assert_approx_eq!(coarse.jacobian[(2, 0)], 0.03 + 1e-4, 1e-9);
    }
}
