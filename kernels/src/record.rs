//! What `#[per_atom]` systems do when the GPU runs them: they record what they would have done, for the GPU backend
//! in `atomecs::gpu` to send to the GPU. Only used on the CPU.
//!
//! The GPU backend is in use whenever the resource [GpuQueue] exists.
use crate::atom::Atom;
use crate::gpu_data::GpuData;
use crate::per_atom::{Linked, PerOther};
use bevy::ecs::component::Mutable;
use bevy::ecs::entity::EntityHashSet;
use bevy::ecs::lifecycle::{HookContext, Insert, Remove};
use bevy::ecs::query::{ArchetypeFilter, QueryFilter};
use bevy::ecs::world::DeferredWorld;
use bevy::prelude::*;
use std::any::TypeId;
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;

/// What a filter asks of an atom.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Condition {
    Has(TypeId),
    Not(Box<Condition>),
    All(Vec<Condition>),
    Any(Vec<Condition>),
}
impl Condition {
    /// The components that it looks at.
    pub fn components(&self, out: &mut Vec<TypeId>) {
        match self {
            Condition::Has(t) => out.push(*t),
            Condition::Not(c) => c.components(out),
            Condition::All(v) | Condition::Any(v) => v.iter().for_each(|c| c.components(out)),
        }
    }
}

/// Tells the GPU backend whenever an atom gains or loses a `C`, through observers. Components of `#[gpu_component]` use
/// [hook_insert] and [hook_remove] instead, which cost much less.
pub fn watch<C: Component>(world: &mut World) {
    world.add_observer(|event: On<Insert<C>>, world: DeferredWorld| {
        let atom = event.event().entity;
        record_change(world, atom, Op::Insert(atom, TypeId::of::<C>()))
    });
    world.add_observer(|event: On<Remove<C>>, world: DeferredWorld| {
        let atom = event.event().entity;
        record_change(world, atom, Op::Remove(atom, TypeId::of::<C>()))
    });
}

/// The `on_insert` hook that `#[gpu_component]` gives a component: tells the GPU backend that an atom gained it.
/// Hooks cost much less than observers, which matters as every component of every atom made is inserted.
pub fn hook_insert<C: Component>(world: DeferredWorld, context: HookContext) {
    let atom = context.entity;
    record_change(world, atom, Op::Insert(atom, TypeId::of::<C>()));
}

/// The `on_remove` hook that `#[gpu_component]` gives a component: tells the GPU backend that an atom lost it.
pub fn hook_remove<C: Component>(world: DeferredWorld, context: HookContext) {
    let atom = context.entity;
    record_change(world, atom, Op::Remove(atom, TypeId::of::<C>()));
}

/// Records `change`, that `atom` gained or lost a component, unless the GPU backend is not in use, the entity is not
/// an atom, or the atom was made or removed since the ops were last taken, which covers the change.
fn record_change(mut world: DeferredWorld, atom: Entity, change: Op) {
    // Most changes are to atoms being made or removed, so that is checked first, without asking for the queue mutably.
    match world.get_resource::<GpuQueue>() {
        Some(queue) if !queue.spawned_or_despawned.contains(&atom) => {}
        _ => return,
    }
    if world
        .get_entity(atom)
        .is_ok_and(|entity| entity.contains::<Atom>())
    {
        world.resource_mut::<GpuQueue>().push(change);
    }
}

/// A component to [watch].
#[derive(Clone, Copy)]
pub struct Watch {
    pub ty: TypeId,
    pub add: fn(&mut World),
}
impl Watch {
    pub fn of<C: Component>() -> Self {
        Watch {
            ty: TypeId::of::<C>(),
            add: watch::<C>,
        }
    }
    /// For a component whose hooks already tell the GPU backend about changes, so nothing is added.
    pub fn by_hooks<C: Component>() -> Self {
        Watch {
            ty: TypeId::of::<C>(),
            add: |_| {},
        }
    }
}

/// A filter of `#[per_atom]`, which kernels can apply. `Changed` and `Added` are not included.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be used as a `filter` in `#[per_atom]`",
    note = "use `With`, `Without`, `Or`, or tuples of these"
)]
pub trait AtomFilter: QueryFilter + ArchetypeFilter {
    fn condition() -> Condition;
    /// The components that it looks at
    fn watch(out: &mut Vec<Watch>);
}
impl<T: Component> AtomFilter for With<T> {
    fn condition() -> Condition {
        Condition::Has(TypeId::of::<T>())
    }
    fn watch(out: &mut Vec<Watch>) {
        out.push(Watch::of::<T>())
    }
}
impl<T: Component> AtomFilter for Without<T> {
    fn condition() -> Condition {
        Condition::Not(Box::new(Condition::Has(TypeId::of::<T>())))
    }
    fn watch(out: &mut Vec<Watch>) {
        out.push(Watch::of::<T>())
    }
}
macro_rules! tuples {
    ($(($($t:ident)*))*) => {
        $(impl<$($t: AtomFilter),*> AtomFilter for ($($t,)*) {
            fn condition() -> Condition {
                Condition::All(vec![$($t::condition()),*])
            }
            #[allow(unused_variables)]
            fn watch(out: &mut Vec<Watch>) {
                $($t::watch(out);)*
            }
        })*
    };
}
tuples!(() (A) (A B) (A B C) (A B C D) (A B C D E));
macro_rules! ors {
    ($(($($t:ident)*))*) => {
        $(impl<$($t: AtomFilter),*> AtomFilter for Or<($($t,)*)> {
            fn condition() -> Condition {
                Condition::Any(vec![$($t::condition()),*])
            }
            fn watch(out: &mut Vec<Watch>) {
                $($t::watch(out);)*
            }
        })*
    };
}
ors!((A) (A B) (A B C) (A B C D) (A B C D E));

/// What an argument is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum Key {
    Atom(TypeId),
    Linked(TypeId),
    Other(TypeId),
    Resource(TypeId),
    /// All grids of one type, for a [Field](crate::field::Field)
    Field(TypeId),
    Random,
}

/// How to move one component of the atoms between Bevy and the GPU.
#[derive(Clone, Copy)]
pub struct Column {
    /// The Bevy component: `T` or `Linked<T, N>`
    pub cpu: TypeId,
    /// Its name, for messages
    pub name: &'static str,
    /// Writes the value of each atom into its slot.
    pub all: fn(&mut World, &mut [u8]),
    /// Writes the values of these atoms one after another. Returns false if none of them has any.
    pub some: fn(&mut World, &[Entity], &mut [u8]) -> bool,
    /// Reads the value of each atom from its slot.
    pub download: fn(&mut World, &[u8]),
    /// For a [Flag](crate::gpu_data::Flag): raises the flag of these atoms.
    pub raise: Option<fn(&mut World, &[Entity])>,
    pub watch: Watch,
}

/// One argument of a recorded function.
#[derive(Clone)]
pub struct Arg {
    pub key: Key,
    pub name: &'static str,
    pub write: bool,
    /// Bytes per atom, or per entity
    pub size: usize,
    /// For resources and other entities: their values when the system ran, one after another.
    pub value: Vec<u8>,
    pub column: Option<Column>,
}

/// Where an atom is kept on the GPU.
pub fn slot(e: Entity) -> usize {
    e.index().index() as usize
}

fn bytes<'a, T: GpuData>(values: impl Iterator<Item = &'a T>) -> Vec<u8> {
    let mut out = vec![];
    for x in values {
        x.put(&mut out)
    }
    out
}

fn write<T: GpuData>(x: &T, out: &mut [u8]) {
    let mut v = Vec::with_capacity(out.len());
    x.put(&mut v);
    out.copy_from_slice(&v);
}

fn cells<C: GpuData + Component<Mutability = Mutable>>() -> Column {
    Column {
        cpu: TypeId::of::<C>(),
        name: std::any::type_name::<C>(),
        watch: match C::HAS_GPU_HOOKS {
            true => Watch::by_hooks::<C>(),
            false => Watch::of::<C>(),
        },
        all: |w, out| {
            if C::size() > 0 {
                for (e, x) in w.query_filtered::<(Entity, &C), With<Atom>>().iter(w) {
                    let s = slot(e) * C::size();
                    write(x, &mut out[s..s + C::size()]);
                }
            }
        },
        some: |w, entities, out| {
            let mut any = false;
            if C::size() > 0 {
                let query = w.query::<&C>();
                for (e, o) in entities.iter().zip(out.chunks_exact_mut(C::size())) {
                    if let Ok(x) = query.get_manual(w, *e) {
                        write(x, o);
                        any = true;
                    }
                }
            }
            any
        },
        download: |w, from| {
            if C::size() > 0 {
                w.query_filtered::<(Entity, &mut C), With<Atom>>()
                    .par_iter_mut(w)
                    .for_each(|(e, mut x)| {
                        let s = slot(e) * C::size();
                        *x = C::get(&mut &from[s..s + C::size()]);
                    });
            }
        },
        raise: C::RAISE.is_some().then_some(raise_flags::<C>),
    }
}

/// Raises the flag `C` of these atoms.
fn raise_flags<C: GpuData + Component<Mutability = Mutable>>(w: &mut World, atoms: &[Entity]) {
    let raise = C::RAISE.expect("only flags are raised");
    for atom in atoms {
        if let Some(mut flag) = w.get_mut::<C>(*atom) {
            raise(&mut flag);
        }
    }
}

impl<T: PerOther + GpuData, const N: usize> GpuData for Linked<T, N> {
    fn size() -> usize {
        T::size() * N
    }
    fn put(&self, out: &mut Vec<u8>) {
        for x in &self.contents {
            x.put(out)
        }
    }
    fn get(from: &mut &[u8]) -> Self {
        Linked {
            contents: std::array::from_fn(|_| T::get(from)),
        }
    }
}

/// An optional `#[other]` value: whether it is there, then the value, or zeros.
impl<T: GpuData> GpuData for Option<T> {
    fn size() -> usize {
        4 + T::size()
    }
    fn put(&self, out: &mut Vec<u8>) {
        match self {
            Some(x) => {
                out.extend(1u32.to_le_bytes());
                x.put(out);
            }
            None => out.extend(std::iter::repeat_n(0, 4 + T::size())),
        }
    }
    fn get(from: &mut &[u8]) -> Self {
        let present = u32::from_le_bytes(from[..4].try_into().unwrap());
        *from = &from[4..];
        let value = T::get(from);
        (present != 0).then_some(value)
    }
}

impl Arg {
    pub fn atom<T: GpuData + Component<Mutability = Mutable>>(write: bool) -> Arg {
        Arg {
            key: Key::Atom(TypeId::of::<T>()),
            name: std::any::type_name::<T>(),
            write,
            size: T::size(),
            value: vec![],
            column: Some(cells::<T>()),
        }
    }
    pub fn linked<T: PerOther + GpuData, const N: usize>(write: bool) -> Arg {
        Arg {
            key: Key::Linked(TypeId::of::<T>()),
            name: std::any::type_name::<T>(),
            write,
            size: T::size() * N,
            value: vec![],
            column: Some(cells::<Linked<T, N>>()),
        }
    }
    /// Seed, step and rounds, the same for every function in a step. Kernels add the stream, the atom and the laser.
    pub fn random(seed: u32, step: u32, rounds: u32) -> Arg {
        Arg {
            key: Key::Random,
            name: "Random",
            write: false,
            size: 12,
            value: [seed, step, rounds]
                .iter()
                .flat_map(|x| x.to_le_bytes())
                .collect(),
            column: None,
        }
    }
    pub fn other<'a, T: GpuData>(values: impl Iterator<Item = &'a T>) -> Arg {
        Arg {
            key: Key::Other(TypeId::of::<T>()),
            name: std::any::type_name::<T>(),
            write: false,
            size: T::size(),
            value: bytes(values),
            column: None,
        }
    }
    /// All grids of type `T`. The argument holds only the [version](crate::field::version) of the field; its bytes
    /// are kept in the queue, and only made again when the version changes.
    pub fn field<T: crate::field::Grid>(
        queue: &GpuQueue,
        version: u64,
        grids: &[&T::Component],
    ) -> Arg {
        let mut fields = queue.fields.lock().unwrap();
        let kept = fields.entry(TypeId::of::<T>()).or_default();
        if kept.0 != version || kept.1.is_empty() {
            *kept = (version, Arc::new(crate::field::gpu_bytes::<T>(grids)));
        }
        Arg {
            key: Key::Field(TypeId::of::<T>()),
            name: std::any::type_name::<T>(),
            write: false,
            size: 8,
            value: version.to_le_bytes().to_vec(),
            column: None,
        }
    }
    pub fn resource<T: GpuData>(value: &T) -> Arg {
        Arg {
            key: Key::Resource(TypeId::of::<T>()),
            name: std::any::type_name::<T>(),
            write: false,
            size: T::size(),
            value: bytes([value].into_iter()),
            column: None,
        }
    }
}

/// Which entities a function runs over, besides atoms.
#[derive(Clone)]
pub struct Over {
    /// What tells these entities apart from others: the [OtherIndex](crate::per_atom::OtherIndex) of linked
    /// values, or else the type of the first `#[other]` argument.
    pub group: TypeId,
    /// Where each entity's linked values are, in the order of the values of `#[other]` arguments.
    pub positions: Vec<usize>,
    /// `N`, for linked values
    pub limit: Option<usize>,
}

/// One call of a `#[per_atom]` system.
#[derive(Clone)]
pub struct Stage {
    pub name: &'static str,
    /// The generic parameters that make a difference to the kernel: types by the last part of their name, and
    /// constants as `_` and their value.
    pub types: Vec<String>,
    pub args: Vec<Arg>,
    pub filter: Condition,
    pub over: Option<Over>,
    /// Identifies the random numbers of this function, see [crate::random].
    pub stream: u32,
    /// The function is [clear_values](crate::clear::clear_values): it sets its one argument, for every atom that has
    /// it, to a value that does not depend on what was there before.
    pub clear: bool,
    /// The components that `filter` looks at
    pub watch: Vec<Watch>,
}

/// The last part of the name of a type, and of each of its parameters: `Strontium88_461` for
/// `atomecs::species::Strontium88_461`, and `Total_Strontium88_461` for `Total<Strontium88_461>`. Kernels for a type
/// are found by it.
pub fn short_name<T>() -> String {
    // `a::Total<b::Rb87, 3>` is `Total_Rb87_3`, as kernel modules are named by `#[per_atom]`.
    let name = std::any::type_name::<T>();
    let mut out = String::new();
    for part in name
        .split(['<', '>', ','])
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        if !out.is_empty() {
            out.push('_');
        }
        out.push_str(&part[part.rfind("::").map_or(0, |i| i + 2)..]);
    }
    out
}

/// What happened, in order. An atom that was added after a function ran is not seen by that function, as on the CPU.
pub enum Op {
    /// Boxed, as a stage is large and most ops are not stages: a step that makes many atoms records an insert for
    /// each of their components.
    Stage(Box<Stage>),
    /// An atom, and its [AtomNumber](crate::atom::AtomNumber)
    Spawn(Entity, u32),
    Insert(Entity, TypeId),
    Remove(Entity, TypeId),
    Despawn(Entity, u32),
}

/// Marks the systems of [clear_values](crate::clear::clear_values), which ask for it, so that the GPU backend can find
/// them in a schedule. It is never inserted.
#[derive(Resource)]
pub struct Clears;

/// Where systems record what the GPU should do. Its presence means that the GPU backend is in use.
#[derive(Resource, Default)]
pub struct GpuQueue {
    pub ops: Mutex<Vec<Op>>,
    /// Components that some functions need and some atoms lack. Adding or removing them is recorded.
    pub watched: HashSet<TypeId>,
    /// Set while the GPU backend removes atoms that kernels have already removed.
    pub quiet: bool,
    /// Atoms made or removed since the ops were last taken. Their components are not recorded one by one: when the
    /// GPU backend applies an [Op::Spawn], it finds all the components that the atom has then, and an [Op::Despawn]
    /// removes them all.
    pub spawned_or_despawned: EntityHashSet,
    /// The [version](crate::field::version) and bytes of each [Field](crate::field::Field), by the type of its grids,
    /// as last recorded
    pub fields: Mutex<HashMap<TypeId, (u64, Arc<Vec<u8>>)>>,
}
impl GpuQueue {
    pub fn record(&self, stage: Stage) {
        self.ops.lock().unwrap().push(Op::Stage(Box::new(stage)));
    }
    pub fn push(&mut self, op: Op) {
        if !self.quiet {
            self.ops.get_mut().unwrap().push(op)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::short_name;

    struct Total<T, const N: usize>(T);
    struct Rb87;

    #[test]
    fn test_short_name() {
        assert_eq!(short_name::<Rb87>(), "Rb87");
        assert_eq!(short_name::<Total<Rb87, 3>>(), "Total_Rb87_3");
        assert_eq!(
            short_name::<Total<Total<Rb87, 1>, 2>>(),
            "Total_Total_Rb87_1_2"
        );
    }
}
