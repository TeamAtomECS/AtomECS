//! Asking for atoms to be removed from the simulation.

use crate::per_atom::gpu_component;

cpu! {
    use bevy::prelude::*;
}

/// Asks for the atom to be removed at the end of this step. Systems and `#[per_atom]` functions raise it; nothing
/// lowers it.
///
/// [DestroyAtomsPlugin](../../atomecs/destructor/struct.DestroyAtomsPlugin.html) marks atoms with a raised flag
/// [ToBeDestroyed](../../atomecs/destructor/struct.ToBeDestroyed.html), and removes them.
#[gpu_component(flag)]
#[derive(Clone, Copy, Component, Default)]
pub struct RemovalRequested(pub bool);
