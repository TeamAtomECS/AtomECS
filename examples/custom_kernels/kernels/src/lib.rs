//! Physics that AtomECS does not come with: a transition of caesium, and a harmonic trap. Everything here is compiled
//! twice: for the CPU, as an ordinary crate the app uses, and into GPU kernels, by the app's `build.rs`.
#![cfg_attr(target_arch = "spirv", no_std)]

use atomecs::atom::{Force, Position};
use atomecs::constant::BOHRMAG;
use atomecs::per_atom::{gpu_component, per_atom};
#[allow(unused_imports)]
use atomecs::real::{self, Real, Vector3, *};

#[cfg(not(target_arch = "spirv"))]
use bevy::prelude::*;

// The D2 line of caesium 133 [Steck, Cesium D Line Data].
atomecs::transition!(
    Caesium133_852D2,
    351_725_718_509_490.0,
    5.234e6,
    11.02,
    BOHRMAG,
    -BOHRMAG,
    0.0
);

/// A harmonic trap, centred on the origin, that pulls every atom back with a force proportional to its distance.
#[gpu_component]
#[derive(Clone, Copy, Resource)]
pub struct HarmonicTrap {
    /// Force per distance from the centre, N/m
    #[gpu(unit = NEWTON / METRE)]
    pub stiffness: Real,
}

/// Adds the force of the [HarmonicTrap].
#[per_atom]
pub fn apply_harmonic_trap_force(trap: Res<HarmonicTrap>, position: &Position, force: &mut Force) {
    // Positions are fixed point on the GPU.
    #[allow(clippy::useless_conversion)]
    let position = Vector3::from(position.pos);
    force.force += position * -trap.stiffness;
}

/// The GPU kernels: those of the caesium transition, and of the trap.
#[cfg(target_arch = "spirv")]
pub mod kernels {
    use super::*;
    atomecs::transition_kernels!(caesium133_852d2, Caesium133_852D2);
    // Made by `#[per_atom]` above, so named without a path.
    apply_harmonic_trap_force_kernel!();
}
