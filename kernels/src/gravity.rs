//! The force of gravity.

use crate::atom::{Force, Mass};
use crate::constant::working as constant;
use crate::per_atom::{gpu_component, per_atom};
#[allow(unused_imports)]
use crate::real::{self, *, Real, Vector3};

cpu! {
    use bevy::prelude::*;
}

/// A resource that indicates that the simulation should apply the force of gravity.
#[gpu_component]
#[derive(Resource, Default, Clone, Copy)]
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
