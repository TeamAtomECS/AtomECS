//! Random numbers for [`#[per_atom]`](crate::per_atom) functions.
//!
//! A number depends only on the [RandomSeed], the [Step](crate::integrator::Step), the [AtomNumber](crate::atom::AtomNumber), the function that asks for it, and the laser if
//! there is one. It does not depend on threads, or on the order in which atoms are stored.
//!
//! The seed is different each time, unless you choose one:
//!
//! ```
//! # use bevy::prelude::*;
//! # use atomecs::random::RandomSeed;
//! # let mut app = App::new();
//! app.insert_resource(RandomSeed(42));
//! ```
//!
//! This makes the scattering of photons repeatable. Atom sources, collisions and repumping do not use the seed yet.
//!
//! ```
//! use atomecs::{atom::Velocity, per_atom::per_atom, random::Random};
//!
//! /// Kicks each atom in a random direction.
//! #[per_atom]
//! fn shake(random: &mut Random, velocity: &mut Velocity) {
//!     velocity.vel += 0.01 * random.direction();
//! }
//! ```

pub use atomecs_kernels::random::*;
