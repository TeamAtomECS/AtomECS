//! Support for analytically defined fields.
//!
//! To use your own field, implement [AnalyticField] for a component, and add an [AnalyticFieldPlugin] for it.

use super::{
    grid::sample_magnetic_grids, uniform::UniformMagneticField, MagneticSystemsSet,
    MagneticsPlugin, NO_STEP,
};
use crate::schedule::SimulationSet;
pub use atomecs_kernels::magnetic::analytic::*;
use bevy::prelude::*;
use std::marker::PhantomData;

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
/// #[atomecs::gpu_component]
/// #[derive(Component, Clone, Copy)]
/// struct Bump(#[gpu(unit = TESLA / (METRE * METRE))] f64);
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
    T: AnalyticField + Component + crate::gpu_data::GpuData,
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
    use crate::atom::{Atom, Position};
    use crate::integrator::AtomECSBatchStrategy;
    use crate::magnetic::quadrupole::{QuadrupoleField2D, QuadrupoleField3D};
    use crate::magnetic::uniform::UniformMagneticField;
    use crate::magnetic::MagneticFieldSampler;
    use assert_approx_eq::assert_approx_eq;
    use nalgebra::{Unit, Vector3};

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
    #[crate::gpu_component]
    #[derive(Component, Clone, Copy)]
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
                Atom,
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
