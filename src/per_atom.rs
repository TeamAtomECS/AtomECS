//! Write physics as a function of one atom, with [`#[per_atom]`](per_atom).
//!
//! The macro turns the function into an ordinary Bevy system, which calls it for every [Atom](crate::atom::Atom) in parallel:
//!
//! ```
//! use atomecs::atom::{Force, Velocity};
//! use atomecs::integrator::IntegrationPlugin;
//! use atomecs::per_atom::{gpu_component, per_atom};
//! use atomecs::schedule::SimulationSet;
//! use bevy::prelude::*;
//!
//! #[gpu_component]
//! #[derive(Resource, Clone, Copy)]
//! struct Drag {
//!     /// In kg/s
//!     #[gpu(unit = KILOGRAM / SECOND)]
//!     coefficient: f64,
//! }
//!
//! /// Slows atoms down.
//! #[per_atom]
//! fn apply_drag(drag: Res<Drag>, velocity: &Velocity, force: &mut Force) {
//!     force.force -= drag.coefficient * velocity.vel;
//! }
//!
//! let mut app = App::new();
//! app.add_plugins(IntegrationPlugin);
//! app.insert_resource(Drag { coefficient: 1.0e-22 });
//! app.add_systems(Update, apply_drag.in_set(SimulationSet::Forces));
//! app.update();
//! ```
//!
//! # Arguments
//!
//! | Argument | Meaning |
//! |---|---|
//! | `x: &X`, `x: &mut X` | A component of the atom. Atoms without it are skipped. |
//! | `x: Res<X>` | A resource. It cannot be changed. |
//! | `random: &mut Random` | Random numbers, see [crate::random]. |
//! | `grids: &Field<G>` | Every grid of type `G`, such as a magnetic field given on a grid, to be sampled at the atom's position. See [crate::field]. |
//! | `#[other] x: &X` | A component of another entity, such as a laser or a magnetic field. The function runs once for each atom and each of these entities. |
//! | `#[other] x: Option<X>` | The same, for a component that some of these entities lack. It is taken by value, as GPUs have no null references. |
//! | `#[linked] x: &X`, `#[linked] x: &mut X` | A value that belongs to an atom *and* a laser, such as the intensity of that laser at the atom. |
//!
//! All `#[other]` arguments belong to the same entity, which is never an [Atom](crate::atom::Atom).
//!
//! # Components and resources
//!
//! The GPU backend runs the same function in a GPU kernel, so every component and resource that it takes must be defined
//! with [`#[gpu_component]`](gpu_component), as `Drag` is above. It stays an ordinary component, or resource, on the CPU.
//! `#[gpu(unit = ...)]` gives the SI unit of a field, from those in [crate::real::gpu_unit], so that kernels can work
//! in units in which `f32` is precise enough. Fields of type `f64` and `Vector3<f64>` are `f32` in kernels.
//!
//! # Choosing entities
//!
//! `filter` chooses atoms, and `other_filter` chooses the other entities. Both use `With`, `Without` and `Or` in the
//! same way as a Bevy query:
//!
//! ```
//! # use atomecs::{atom::Force, laser::gaussian::GaussianBeam, per_atom::per_atom};
//! # use bevy::prelude::*;
//! # #[derive(Component)] struct Rubidium;
//! # #[derive(Component)] struct PushBeam;
//! #[per_atom(filter = With<Rubidium>, other_filter = With<PushBeam>)]
//! fn push(#[other] beam: &GaussianBeam, force: &mut Force) {
//!     force.force += 1.0e-24 * beam.direction;
//! }
//! ```
//!
//! # Linked values
//!
//! The component [`Linked<X, N>`](Linked) holds an `X` for each of up to `N` lasers. A system with `#[linked]` arguments
//! has `N` as its first generic argument, e.g. `my_system::<N>` or `my_system::<N, T>`. Implement [PerOther] for a type to use
//! it as a linked value.
//!
//! The function only runs for the lasers that match. To add up over lasers, set the total to zero in one system
//! and add to it in another.
//!
//! # Mistakes found by the compiler
//!
//! Several atoms are processed at once, so they cannot write to the same laser:
//!
//! ```compile_fail
//! # use atomecs::{atom::Force, laser::gaussian::GaussianBeam, per_atom::per_atom};
//! #[per_atom]
//! fn wrong(force: &Force, #[other] beam: &mut GaussianBeam) {}
//! ```
//!
//! Filters can only ask which components an entity has, so `Added` and `Changed` are not allowed:
//!
//! ```compile_fail
//! # use atomecs::{atom::Force, per_atom::per_atom};
//! # use bevy::prelude::*;
//! #[per_atom(filter = Changed<Force>)]
//! fn wrong(force: &mut Force) {}
//! ```

pub use atomecs_kernels::per_atom::*;
