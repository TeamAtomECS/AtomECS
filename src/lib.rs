//! # AtomECS
//!
//! AtomECS is a high-performance code for simulating the motion of ultracold atoms.
//!
//! See the repository [readme](https://github.com/TeamAtomECS/AtomEC) for more information.

// `#[per_atom]` refers to `::atomecs`, so that it works here and in crates which use AtomECS.
extern crate self as atomecs;

// The physics of a single atom is in the `kernels` crate.
pub use atomecs_kernels::{atom, constant, maths, transition};

pub mod atom_sources;
pub mod collisions;
pub mod destructor;
pub mod dipole;
pub mod bevy_bridge;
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
