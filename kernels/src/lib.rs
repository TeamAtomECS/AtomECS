//! The per-atom physics of AtomECS, and the components it uses.
//!
//! Everything here is also available from the `atomecs` crate, which adds the plugins that run it. It is a
//! separate crate so that it can later be compiled for the GPU as well.

// `#[per_atom]` refers to `::atomecs`, which users depend on.
extern crate self as atomecs;

pub mod atom;
pub mod constant;
pub mod dipole;
pub mod gravity;
pub mod integrator;
pub mod laser;
pub mod laser_cooling;
pub mod magnetic;
pub mod maths;
pub mod per_atom;
pub mod ramp;
pub mod random;
pub mod species;
