//! The force of gravity.

use crate::atom::{Force, Mass};
use crate::constant;
use crate::per_atom::per_atom;
use bevy::prelude::*;
use nalgebra::Vector3;

/// A resource that indicates that the simulation should apply the force of gravity.
#[derive(Resource, Default)]
pub struct GravityConfiguration {
    pub apply_gravity: bool,
}

/// Adds the force of gravity, if it is enabled in the [GravityConfiguration].
#[per_atom]
pub fn apply_gravitational_forces(
    config: Res<GravityConfiguration>,
    mass: &Mass,
    force: &mut Force,
) {
    if config.apply_gravity {
        force.force += mass.value * constant::AMU * constant::GC * Vector3::new(0., 0., -1.);
    }
}
