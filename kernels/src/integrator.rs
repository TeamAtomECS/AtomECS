//! Integrates trajectories.

use crate::atom::*;
use crate::constant::working as constant;
use crate::per_atom::{gpu_component, per_atom};
#[allow(unused_imports)]
use crate::real::{self, *, Real, Vector3};

cpu! {
    use bevy::ecs::batching::BatchingStrategy;
    use bevy::prelude::*;

    /// Tracks the number of the current integration step.
    #[derive(Resource, Default)]
    pub struct Step {
        pub n: u64,
    }
}

/// The timestep used for the integration.
///
/// The duration of the timestep should be sufficiently small to resolve the fastest timescale of motion,
/// otherwise significant numerical errors will accumulate during the integration.
/// For a typical magneto-optical trap simulation, the timestep should be around 1us.
/// Decreasing the timestep further will not improve the accuracy, and will require more integration steps
/// to simulate the same total simulation time.
#[gpu_component]
#[derive(Resource, Clone, Copy)]
pub struct Timestep {
    /// Duration of the simulation timestep, in SI units of seconds.
    #[gpu(unit = SECOND)]
    pub delta: Real,
}

cpu! {
    impl Default for Timestep {
        fn default() -> Self {
            Timestep { delta: 1.0e-6 }
        }
    }

    #[derive(Resource, Clone)]
    pub struct AtomECSBatchStrategy(pub BatchingStrategy);
    impl Default for AtomECSBatchStrategy {
        fn default() -> Self {
            AtomECSBatchStrategy(BatchingStrategy::fixed(1024))
        }
    }

    /// Counts the integration step that now begins.
    pub fn increment_step(mut step: ResMut<Step>) {
        step.n += 1;
    }
}

/// Integrates position using a velocity-verlet integration approach.
/// Stores the value of [Force] from the previous frame in the [OldForce] component.
///
/// The timestep duration is specified by the [Timestep] system resource.
#[per_atom]
pub fn velocity_verlet_integrate_position(
    timestep: Res<Timestep>,
    position: &mut Position,
    old_force: &mut OldForce,
    velocity: &Velocity,
    force: &Force,
    mass: &Mass,
) {
    let dt = timestep.delta;
    position.pos = position.pos
        + velocity.vel * dt
        + force.force / (constant::AMU * mass.value) / 2.0 * dt * dt;
    old_force.0 = *force;
}

/// Integrates velocity using the velocity-verlet method, and the average of `Force` this frame and `OldForce` from the previous frame.
///
/// The timestep duration is specified by the [Timestep] system resource
#[per_atom]
pub fn velocity_verlet_integrate_velocity(
    timestep: Res<Timestep>,
    velocity: &mut Velocity,
    force: &Force,
    old_force: &OldForce,
    mass: &Mass,
) {
    velocity.vel +=
        (force.force + old_force.0.force) / (constant::AMU * mass.value) / 2.0 * timestep.delta;
}

/// Resets force to zero at the start of each simulation step.
#[per_atom]
pub fn clear_force(force: &mut Force) {
    force.force = Vector3::zeros();
}

/// Stores the value of the force calculation from the previous frame.
#[gpu_component]
#[derive(Component, Default, Clone, Copy)]
pub struct OldForce(pub Force);
