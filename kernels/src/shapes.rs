//! Shapes of volumes, which can say whether they contain a point.

use crate::per_atom::gpu_component;
#[allow(unused_imports)]
use crate::real::{self, Real, Vector3, *};

cpu! {
    use bevy::prelude::*;
}

/// A shape that can say whether it contains a point.
pub trait Volume {
    /// Whether the volume, centred at `volume_position`, contains `entity_position`.
    fn contains(&self, volume_position: &Vector3, entity_position: &Vector3) -> bool;
}

/// A cylindrical shape
#[gpu_component]
#[derive(Clone, Copy, Component)]
#[component(storage = "SparseSet")]
pub struct Cylinder {
    /// Radius of the cylindrical volume.
    #[gpu(unit = METRE)]
    pub radius: Real,
    /// Length of the cylindrical volume.
    #[gpu(unit = METRE)]
    pub length: Real,
    /// A normalised vector, aligned to the direction of the cylinder.
    pub direction: Vector3,
    /// A normalised vector, aligned perpendicular to the cylinder.
    pub perp_x: Vector3,
    /// A normalised vector, aligned perpendicular to the cylinder.
    pub perp_y: Vector3,
}

cpu! {
    impl Cylinder {
        pub fn new(radius: f64, length: f64, direction: Vector3) -> Cylinder {
            let dir = Vector3::new(0.23, 1.2, 0.4563).normalize();
            let perp_x = direction.normalize().cross(&dir);
            let perp_y = direction.normalize().cross(&perp_x);
            Cylinder {
                radius,
                length,
                direction: direction.normalize(),
                perp_x,
                perp_y,
            }
        }
    }
}

impl Volume for Cylinder {
    fn contains(&self, volume_position: &Vector3, entity_position: &Vector3) -> bool {
        let delta = volume_position - entity_position;
        let projection = delta.dot(&self.direction);
        if projection.abs() > self.length / 2.0 {
            return false;
        }
        let orthogonal = delta - self.direction * projection;
        orthogonal.norm_squared() < self.radius * self.radius
    }
}

/// A sphere.
#[gpu_component]
#[derive(Clone, Copy, Component)]
#[component(storage = "SparseSet")]
pub struct Sphere {
    #[gpu(unit = METRE)]
    pub radius: Real,
}

impl Volume for Sphere {
    fn contains(&self, volume_position: &Vector3, entity_position: &Vector3) -> bool {
        let delta = entity_position - volume_position;
        delta.norm_squared() < self.radius * self.radius
    }
}

/// A cuboid.
#[gpu_component]
#[derive(Clone, Copy, Component)]
#[component(storage = "SparseSet")]
pub struct Cuboid {
    /// The dimension of the cuboid volume, from center to vertex (1,1,1).
    #[gpu(unit = METRE)]
    pub half_width: Vector3,
}

impl Volume for Cuboid {
    fn contains(&self, volume_position: &Vector3, entity_position: &Vector3) -> bool {
        let delta = entity_position - volume_position;
        delta.x.abs() < self.half_width.x
            && delta.y.abs() < self.half_width.y
            && delta.z.abs() < self.half_width.z
    }
}
