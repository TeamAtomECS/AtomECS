//! # AtomECS
//!
//! AtomECS is a high-performance code for simulating the motion of ultracold atoms.
//!
//! See the repository [readme](https://github.com/TeamAtomECS/AtomEC) for more information.

// `#[per_atom]` and the derives refer to `::atomecs`, so that they work here and in crates which use AtomECS.
extern crate self as atomecs;

// The physics of a single atom is in the `kernels` crate.
pub use atomecs_kernels::per_atom::gpu_component;
pub use atomecs_kernels::{atom, constant, field, gpu_data, maths, real, record, transition};

pub mod atom_sources;
pub mod bevy_bridge;
pub mod clear;
pub mod collisions;
pub mod destructor;
pub mod dipole;
pub mod flag;
#[cfg(feature = "gpu")]
pub mod gpu;
pub mod gravity;
pub mod initiate;
pub mod integration_tests;
pub mod integrator;
pub mod laser;
pub mod laser_cooling;
pub mod magnetic;
pub mod output;
pub mod per_atom;
pub mod ramp;
pub mod random;
pub mod schedule;
pub mod shapes;
pub mod sim_region;
pub mod simulation;
pub mod species;
