//! Uniform magnetic fields
use super::analytic::AnalyticField;
use crate::per_atom::gpu_component;
#[allow(unused_imports)]
use crate::real::{self, *, Real, Vector3};

cpu! {
    use crate::ramp::Lerp;
    use bevy::prelude::*;
}

/// A component representing a uniform bias field, of the form `B = [ B_x, B_y, B_z ]`
#[gpu_component]
#[derive(Clone, Copy, Component, Lerp)]
#[component(storage = "SparseSet")]
pub struct UniformMagneticField {
    /// Vector field components with respect to the x,y,z cartesian axes, in units of Tesla.
    #[gpu(unit = TESLA)]
    pub field: Vector3,
}
impl AnalyticField for UniformMagneticField {
    fn get_field(&self, _origin: Vector3, _field_point: Vector3) -> Vector3 {
        self.field
    }

    fn get_jacobian(
        &self,
        _origin: Vector3,
        _field_point: Vector3,
    ) -> Option<Matrix3> {
        Some(Matrix3::zeros())
    }
}

cpu! {
    impl UniformMagneticField {
        /// Create a UniformMagneticField with components specified in units of Gauss.
        pub fn gauss(components: Vector3) -> UniformMagneticField {
            UniformMagneticField {
                field: components * 1.0e-4,
            }
        }

        /// Create a UniformMagneticField with components specified in units of Tesla.
        pub fn tesla(components: Vector3) -> UniformMagneticField {
            UniformMagneticField { field: components }
        }
    }
}
