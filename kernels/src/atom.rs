//! Common atom components and systems.

use crate::clear::Clearable;
use crate::per_atom::gpu_component;
#[allow(unused_imports)]
use crate::real::{self, Real, Vector3, *};

cpu! {
    use crate::record::{GpuQueue, Op};
    use bevy::ecs::{lifecycle::HookContext, world::DeferredWorld};
    use bevy::prelude::*;
    use std::fmt;
}

/// Position of an entity in space, with respect to cartesian x,y,z axes.
///
/// SI units (metres)
#[gpu_component]
#[derive(Clone, Copy, Component)]
pub struct Position {
    /// position in 3D in units of m
    #[gpu(unit = METRE, fixed = 6)]
    pub pos: Vector3,
}

cpu! {
    impl Default for Position {
        fn default() -> Self {
            Position {
                pos: Vector3::new(0.0, 0.0, 0.0),
            }
        }
    }

    impl fmt::Display for Position {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "({:?},{:?},{:?})", self.pos[0], self.pos[1], self.pos[2])
        }
    }
}

/// Velocity of an entity in space, with respect to cartesian x,y,z axes.
///
/// SI units (metres/second)
#[gpu_component]
#[derive(Clone, Copy, Component)]
pub struct Velocity {
    /// velocity vector in 3D in units of m/s
    #[gpu(unit = METRE / SECOND, fixed = 16)]
    pub vel: Vector3,
}

cpu! {
    impl fmt::Display for Velocity {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "({:?},{:?},{:?})", self.vel[0], self.vel[1], self.vel[2])
        }
    }

    /// Initial velocity of an atom.
    ///
    /// See [Velocity](struct.Velocity.html).
    #[derive(Component)]
    pub struct InitialVelocity {
        /// velocity vector in 3D in units of m/s
        pub vel: Vector3,
    }
}

/// Force applied to an entity, with respect to cartesian x,y,z axes.
///
/// SI units (Newtons)
///
/// Cleared at the start of each step, before systems add to it.
#[gpu_component]
#[derive(Copy, Clone, Component, Default, Clearable)]
pub struct Force {
    /// force vector in 3D in units of N
    #[gpu(unit = NEWTON)]
    pub force: Vector3,
}


/// Inertial and Gravitational mass of an entity
///
/// Mass is specified in atom mass units (amu).
#[gpu_component]
#[derive(Clone, Copy, Component)]
pub struct Mass {
    /// mass value in atom mass units
    pub value: Real,
}

cpu! {
    /// Component that marks an entity as an [atom](struct.Atom.html).
    /// This provides a simple way for systems to get only [atom](struct.Atom.html)s, even though non-atom entities may also share components, eg [position](struct.Position.html).
    ///
    /// Systems defined with [`#[per_atom]`](crate::per_atom) only run for atoms.
    #[derive(Default, Component)]
    #[component(on_add = number_atom, on_despawn = atom_despawned, on_remove = atom_removed)]
    #[require(AtomNumber)]
    pub struct Atom;

    /// Counts atoms in the order they are created. Assigned when [Atom] is added.
    ///
    /// Unlike an [Entity], it is never used again for another atom. Random numbers depend on it.
    #[derive(Default, Component, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
    pub struct AtomNumber(pub u32);

    /// The number of atoms created so far.
    #[derive(Default, Resource)]
    struct AtomsCreated(u32);

    fn number_atom(mut world: DeferredWorld, context: HookContext) {
        // The GPU backend finds all the atom's components when it applies the spawn, so inserts are not recorded.
        if let Some(mut gpu) = world.get_resource_mut::<GpuQueue>() {
            gpu.spawned_or_despawned.insert(context.entity);
        }
        // A hook cannot add the resource itself, so use a command. It runs as soon as the atom is complete.
        world.commands().queue(move |world: &mut World| {
            let mut created = world.get_resource_or_init::<AtomsCreated>();
            let number = created.0;
            created.0 = number.wrapping_add(1);
            if let Some(mut atom) = world.get_mut::<AtomNumber>(context.entity) {
                atom.0 = number;
                if let Some(mut gpu) = world.get_resource_mut::<GpuQueue>() {
                    gpu.push(Op::Spawn(context.entity, number));
                }
            }
        });
    }

    /// Bevy runs this before the atom loses its other components, and before [atom_removed], so that their removals
    /// are not recorded: the despawn removes them all.
    fn atom_despawned(mut world: DeferredWorld, context: HookContext) {
        if let Some(mut gpu) = world.get_resource_mut::<GpuQueue>() {
            gpu.spawned_or_despawned.insert(context.entity);
        }
    }

    fn atom_removed(mut world: DeferredWorld, context: HookContext) {
        let number = world.get::<AtomNumber>(context.entity).map_or(0, |n| n.0);
        if let Some(mut gpu) = world.get_resource_mut::<GpuQueue>() {
            gpu.push(Op::Despawn(context.entity, number));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_atom_numbers() {
        let mut world = World::new();
        let one = world.spawn(Atom).id();
        world.spawn_batch((0..3).map(|_| Atom));
        world.despawn(one);
        world.commands().spawn(Atom);
        world.commands().spawn(Atom);
        world.flush();
        let mut numbers: Vec<_> = world
            .query::<&AtomNumber>()
            .iter(&world)
            .map(|n| n.0)
            .collect();
        numbers.sort();
        assert_eq!(numbers, [1, 2, 3, 4, 5]);
    }
}
