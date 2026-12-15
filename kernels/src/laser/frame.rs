//! Reference frame orthogonal to the beam

use crate::per_atom::gpu_component;
#[allow(unused_imports)]
use crate::real::{self, *, Real, Vector3};

cpu! {
    use bevy::prelude::*;
}

/// A component that stores the orthonormal basis vectors of a reference frame orthogonal to the beam.
#[gpu_component]
#[derive(Clone, Copy, Component)]
#[component(storage = "SparseSet")]
pub struct Frame {
    pub x_vector: Vector3,
    pub y_vector: Vector3,
}

cpu! {
    impl Frame {
        pub fn from_direction(beam_direction: Vector3, x_vector: Vector3) -> Self {
            let scalar_product: f64 = Vector3::dot(&beam_direction, &x_vector);
            if scalar_product != 0.0 {
                panic!("You entered non-orthogonal vectors!");
            }
            if beam_direction.norm() * x_vector.norm() == 0.0 {
                panic!("At least one of the entered vectors is zero!");
            }
            let orth_vector: Vector3 = Vector3::cross(&beam_direction, &x_vector).normalize();
            let x_vector = x_vector.normalize();
            Frame {
                x_vector,
                y_vector: orth_vector,
            }
        }
    }
}

