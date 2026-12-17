//! The per-atom physics of AtomECS, and the components it uses.
//!
//! Everything here is also available from the `atomecs` crate, which adds the plugins that run it. It is a
//! separate crate so that it can also be compiled into GPU kernels, by `kernels/shaders`. There, only the per-atom
//! functions and the components they use exist, without Bevy; see [real] for the numbers they use.
#![cfg_attr(target_arch = "spirv", no_std)]

// `#[per_atom]` refers to `::atomecs`, which users depend on.
extern crate self as atomecs;

/// Items which only exist on the CPU, not in GPU kernels.
macro_rules! cpu {
    ($($item:item)*) => {
        $(#[cfg(not(target_arch = "spirv"))] $item)*
    };
}

pub mod atom;
pub mod clear;
pub mod constant;
pub mod destructor;
pub mod dipole;
pub mod field;
#[cfg(not(target_arch = "spirv"))]
pub mod gpu_data;
pub mod gravity;
pub mod integrator;
pub mod laser;
pub mod laser_cooling;
pub mod magnetic;
pub mod maths;
pub mod per_atom;
#[cfg(not(target_arch = "spirv"))]
pub mod ramp;
pub mod random;
pub mod real;
#[cfg(not(target_arch = "spirv"))]
pub mod record;
pub mod shapes;
pub mod sim_region;
pub mod species;
