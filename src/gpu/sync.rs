//! Looks at what every system reads and writes, and inserts a sync before each one that looks at atoms on the CPU.
//! Conditions (`run_if`) are treated the same way, whether they belong to a system or to a set. Also adds a system
//! before everything else, and one after, which finishes the work of the step.
//!
//! It also makes the [GpuGraph] of the schedule: the `#[per_atom]` functions and the syncs, in order.
use super::graph::{GpuGraph, KernelEnd, Kind, Node};
use super::{Gpu, Newer};
use crate::atom::Atom;
use crate::destructor::RemovalRequested;
use crate::record::{Clears, GpuQueue, Op};
use bevy::ecs::component::ComponentId;
use bevy::ecs::schedule::{
    graph, ApplyDeferred, ConditionWithAccess, FlattenedDependencies, NodeId, ScheduleBuildError,
    ScheduleBuildPass, ScheduleGraph, SystemKey, SystemSetKey,
};
use bevy::ecs::system::SystemAccess;
use bevy::platform::hash::FixedHasher;
use bevy::prelude::*;
use std::any::TypeId;
use std::collections::{HashMap, HashSet};

/// Catches up with the GPU, copies to Bevy what it changed of `reads` and `writes` (or everything), and notes that
/// `writes` will be newer on the CPU. `kernel_end`: where in the step a kernel dispatched now would end. `deferred`:
/// the system has commands, which may change atoms.
pub(super) fn sync(
    w: &mut World,
    kernel_end: KernelEnd,
    reads: &[ComponentId],
    writes: &[ComponentId],
    everything: bool,
    deferred: bool,
) {
    let wanted = |id: ComponentId| everything || reads.contains(&id) || writes.contains(&id);
    // Only functions that use what the system looks at need to run now. Leaving the rest to join later ones makes
    // fewer, larger kernels, which need not store what they pass to each other. But functions read which components
    // atoms have, and their values, when they run, so they must run before any commands that change atoms.
    //
    // Atoms made, removed, or given or stripped of components since the last flush must reach the GPU before anything
    // is copied back. Otherwise a new atom has no slot yet, or has the slot of an atom that was removed (Bevy reuses
    // entity indices), and gets that atom's values; and a component just inserted is overwritten.
    let pending = {
        let queue = w.resource::<GpuQueue>();
        let ops = queue.ops.lock().unwrap();
        ops.iter().any(|op| match op {
            Op::Stage(s) => {
                everything
                    || deferred
                    || s.args.iter().any(|a| {
                        a.column
                            .is_some_and(|c| w.components().get_id(c.cpu).is_some_and(wanted))
                    })
            }
            Op::Spawn(..) | Op::Despawn(..) | Op::Insert(..) | Op::Remove(..) => true,
        })
    };
    w.resource_scope(|w, mut g: Mut<Gpu>| {
        if pending {
            g.flush(w, kernel_end);
        }
        // Whatever looks at atoms must not see one that has left.
        g.despawn_removed(w);
        g.download(
            w,
            |id| everything || reads.contains(&id) || writes.contains(&id),
            everything,
        );
        for c in g.columns.values_mut() {
            if w.components()
                .get_id(c.info.cpu)
                .is_some_and(|id| everything || writes.contains(&id))
            {
                c.newer = Newer::Cpu;
            }
        }
    });
}

fn begin(w: &mut World) {
    w.resource_mut::<Ran>().0.clear();
}

fn end(w: &mut World) {
    w.resource_scope(|w, mut g: Mut<Gpu>| g.end_step(w));
}

/// Which systems and sets had their conditions met in this run
#[derive(Resource, Default)]
struct Ran(HashSet<NodeId>);

/// What `#[per_atom]` systems use
#[derive(Resource, Default)]
struct Known {
    /// Components of atoms
    atoms: HashSet<ComponentId>,
    /// Components of lasers and the like
    others: HashSet<ComponentId>,
}

/// What something wants from the atoms
#[derive(Clone, Default)]
struct Look {
    reads: HashSet<ComponentId>,
    writes: HashSet<ComponentId>,
    everything: bool,
    looks: bool,
    /// Has commands
    deferred: bool,
}

impl Known {
    fn look(&self, access: &SystemAccess, atom: ComponentId) -> Look {
        let mut l = Look::default();
        match access {
            SystemAccess::None => {}
            // It can look at anything, so everything is synced for it.
            SystemAccess::Exclusive => {
                l.everything = true;
                l.looks = true;
            }
            SystemAccess::Shared(a) => {
                for f in a.filtered_accesses() {
                    // A query for lasers cannot match atoms, even if it uses `Position`.
                    if f.with_filters().any(|c| self.others.contains(&c))
                        || f.without_filters().any(|c| c == atom)
                    {
                        continue;
                    }
                    for c in &self.atoms {
                        let (r, x) = (f.access().has_read(*c), f.access().has_write(*c));
                        if r || x {
                            l.reads.insert(*c);
                        }
                        if x {
                            l.writes.insert(*c);
                        }
                        l.looks |= r
                            || x
                            || f.access().has_archetypal(*c)
                            || f.with_filters().any(|y| y == *c);
                    }
                }
            }
        }
        l
    }
}

/// True if the conditions of this system or set were met.
fn follow(w: &mut World, node: NodeId) -> ConditionWithAccess {
    let mut c: Box<dyn bevy::ecs::system::ReadOnlySystem<In = (), Out = bool>> =
        Box::new(IntoSystem::into_system(move |r: Res<Ran>| {
            r.0.contains(&node)
        }));
    let access = c.initialize(w);
    ConditionWithAccess {
        condition: c,
        access,
    }
}

/// Adds a system after `first` and before `then`.
fn add<M>(
    graph: &mut ScheduleGraph,
    deps: &mut FlattenedDependencies<'_>,
    first: &[SystemKey],
    then: &[SystemKey],
    conditions: Vec<ConditionWithAccess>,
    f: impl IntoSystem<(), (), M>,
) -> SystemKey {
    let s = graph
        .systems
        .insert(Box::new(IntoSystem::into_system(f)), vec![]);
    *graph.systems.get_conditions_mut(s).unwrap() = conditions;
    for b in first {
        deps.add_edge(*b, s);
    }
    for t in then {
        deps.add_edge(s, *t);
    }
    s
}

fn incoming(deps: &FlattenedDependencies<'_>, key: SystemKey) -> Vec<SystemKey> {
    deps.graph()
        .neighbors_directed(key, graph::Direction::Incoming)
        .collect()
}

/// See the module.
#[derive(Debug, Default)]
pub(super) struct SyncPass {
    members: HashMap<SystemSetKey, Vec<SystemKey>>,
}

impl ScheduleBuildPass for SyncPass {
    type EdgeOptions = ();
    fn add_dependency(&mut self, _: NodeId, _: NodeId, _: Option<&()>) {}
    fn collapse_set(
        &mut self,
        set: SystemSetKey,
        systems: &indexmap::IndexSet<SystemKey, FixedHasher>,
        _: &graph::DiGraph<NodeId>,
    ) -> impl Iterator<Item = (NodeId, NodeId)> {
        self.members.insert(set, systems.iter().copied().collect());
        std::iter::empty()
    }
    fn build(
        &mut self,
        w: &mut World,
        graph: &mut ScheduleGraph,
        mut deps: FlattenedDependencies<'_>,
    ) -> Result<(), ScheduleBuildError> {
        w.init_resource::<Ran>();
        w.init_resource::<Known>();
        let (queue, atom, clears) = (
            w.register_component::<GpuQueue>(),
            w.register_component::<Atom>(),
            w.register_component::<Clears>(),
        );
        // Systems that may not run in a step, before the conditions are moved to syncs
        let conditional: HashSet<SystemKey> = graph
            .systems
            .iter()
            .map(|(key, ..)| key)
            .filter(|key| {
                graph
                    .systems
                    .get_conditions(*key)
                    .is_some_and(|c| !c.is_empty())
            })
            .chain(
                self.members
                    .iter()
                    .filter(|(set, _)| {
                        graph
                            .system_sets
                            .get_conditions(**set)
                            .is_some_and(|c| !c.is_empty())
                    })
                    .flat_map(|(_, members)| members.iter().copied()),
            )
            .collect();
        let mut known = w.remove_resource::<Known>().unwrap();
        known.atoms.insert(atom);
        // `#[per_atom]` systems are the ones that use the queue. Their queries say what belongs to atoms, and what to
        // lasers and the like.
        let mut mine = HashSet::new();
        let mut others = HashSet::new();
        for (key, ..) in graph.systems.iter() {
            let SystemAccess::Shared(a) = graph.systems.get(key).unwrap().access().clone() else {
                continue;
            };
            if !a.combined_access().has_read(queue) {
                continue;
            }
            mine.insert(key);
            for f in a.filtered_accesses() {
                if f.with_filters().any(|c| c == atom) {
                    known.atoms.extend(f.with_filters());
                    if let Some(used) = f.access().reads().as_finite_set() {
                        known.atoms.extend(used.iter());
                    }
                } else if f.without_filters().any(|c| c == atom) {
                    others.extend(f.with_filters())
                }
            }
        }
        known.others.extend(others);
        // Atoms whose removal is requested are despawned at the next sync, without the CPU reading the flag. So a
        // system that reads the flag, such as `mark_raised_flags`, needs no sync of its own: on the GPU, it never sees
        // the flag raised.
        known
            .atoms
            .remove(&w.register_component::<RemovalRequested>());
        let atoms = known.atoms.clone();
        known.others.retain(|c| !atoms.contains(c));
        // The nodes of the GpuGraph, by the key of their system: first the `#[per_atom]` systems, then each sync as it
        // is added, for the CPU system or condition that it comes before.
        let mut nodes: Vec<(SystemKey, Node)> = mine
            .iter()
            .map(|&key| {
                let system = graph.systems.get(key).unwrap();
                let is_clear_values = match system.access() {
                    SystemAccess::Shared(a) => a.combined_access().has_read(clears),
                    _ => false,
                };
                let node = Node {
                    name: short(&system.name().to_string()),
                    kind: match is_clear_values {
                        true => Kind::ClearValues,
                        false => Kind::PerAtomGpu,
                    },
                    components: known
                        .look(system.access(), atom)
                        .reads
                        .into_iter()
                        .collect(),
                    runs_after: Default::default(),
                    runs_every_step: !conditional.contains(&key),
                };
                (key, node)
            })
            .collect();
        fn all(known: &Known, atom: ComponentId, c: Option<&[ConditionWithAccess]>) -> Look {
            c.unwrap_or_default()
                .iter()
                .map(|c| known.look(&c.access, atom))
                .fold(Look::default(), |mut a, b| {
                    a.reads.extend(b.reads);
                    a.looks |= b.looks;
                    a.everything |= b.everything;
                    a
                })
        }
        // `#[per_atom]` systems need no sync, but their conditions may.
        let systems: Vec<(SystemKey, Look, Look)> = graph
            .systems
            .iter()
            .filter(|(_, s, _)| s.system_type() != TypeId::of::<ApplyDeferred>())
            .map(|(key, ..)| {
                let own = match mine.contains(&key) {
                    true => Look::default(),
                    false => {
                        let system = graph.systems.get(key).unwrap();
                        let mut look = known.look(system.access(), atom);
                        look.deferred = system.has_deferred();
                        look
                    }
                };
                (
                    key,
                    own,
                    all(&known, atom, graph.systems.get_conditions(key)),
                )
            })
            .filter(|s| s.1.looks || s.2.looks)
            .collect();
        let on_cpu = |w: &mut World, l: &Look, name: &str| {
            let mut read: Vec<String> = l
                .reads
                .iter()
                .map(|c| short(&w.components().get_name(*c).unwrap().to_string()))
                .collect();
            read.sort();
            let what = match (l.everything, read.is_empty()) {
                (true, _) => "everything".to_string(),
                (false, true) => "nothing".to_string(),
                (false, false) => read.join(", "),
            };
            let mut g = w.resource_mut::<Gpu>();
            g.syncs.push(format!("{what} before {}", short(name)));
        };
        // A sync, which comes just before the node with index `node_index`
        let sync_for = |l: &Look, node_index: usize| {
            let (r, x, e) = (
                l.reads.iter().copied().collect::<Vec<_>>(),
                l.writes.iter().copied().collect::<Vec<_>>(),
                l.everything,
            );
            let d = l.deferred;
            move |w: &mut World| sync(w, KernelEnd::BeforeNode(node_index), &r, &x, e, d)
        };
        // The node of a CPU system or condition. An exclusive system has no known components, as it may use any.
        let cpu_node = |name: String, l: &Look, runs_every_step: bool| Node {
            name: short(&name),
            kind: match l.everything {
                true => Kind::WorldCpu,
                false => Kind::Cpu,
            },
            components: l.reads.iter().copied().collect(),
            runs_after: Default::default(),
            runs_every_step,
        };

        // A set's conditions are asked once, before its first system. So that a sync can know the answer too, a
        // system asks them, and the set follows.
        let mut gated: HashMap<SystemKey, Vec<NodeId>> = HashMap::new();
        let mut gates = vec![];
        for (set, members) in &self.members {
            if graph
                .system_sets
                .get_conditions(*set)
                .is_none_or(|c| c.is_empty())
            {
                continue;
            }
            let l = all(&known, atom, graph.system_sets.get_conditions(*set));
            if !l.looks && !members.iter().any(|m| systems.iter().any(|s| s.0 == *m)) {
                continue;
            }
            // Whatever comes before the set, but not between its systems
            let (mut later, mut next): (HashSet<SystemKey>, Vec<SystemKey>) =
                (members.iter().copied().collect(), members.clone());
            while let Some(k) = next.pop() {
                for n in deps
                    .graph()
                    .neighbors_directed(k, graph::Direction::Outgoing)
                {
                    if later.insert(n) {
                        next.push(n);
                    }
                }
            }
            let first: Vec<_> = members
                .iter()
                .flat_map(|m| incoming(&deps, *m))
                .filter(|k| !later.contains(k))
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            let node = NodeId::Set(*set);
            let conditions = std::mem::replace(
                graph.system_sets.get_conditions_mut(*set).unwrap(),
                vec![follow(w, node)],
            );
            let gate = add(
                graph,
                &mut deps,
                &first,
                members,
                conditions,
                move |mut ran: ResMut<Ran>| {
                    ran.0.insert(node);
                },
            );
            gates.push(gate);
            if l.looks {
                on_cpu(w, &l, "the condition of a set");
                let f = sync_for(&l, nodes.len());
                let key = add(graph, &mut deps, &first, &[gate], vec![], f);
                nodes.push((key, cpu_node("the condition of a set".into(), &l, false)));
            }
            for m in members {
                gated.entry(*m).or_default().push(node);
            }
        }

        for (key, own, condition) in systems {
            let gates = |w: &mut World| {
                gated
                    .get(&key)
                    .into_iter()
                    .flatten()
                    .map(|n| follow(w, *n))
                    .collect::<Vec<_>>()
            };
            let name = graph.systems.get(key).unwrap().name().to_string();
            if condition.looks {
                let what = format!("the condition of {name}");
                on_cpu(w, &condition, &what);
                let (first, conditions) = (incoming(&deps, key), gates(w));
                let f = sync_for(&condition, nodes.len());
                let sync = add(graph, &mut deps, &first, &[key], conditions, f);
                let runs_every_step = !conditional.contains(&key);
                nodes.push((sync, cpu_node(what, &condition, runs_every_step)));
            }
            if own.looks {
                on_cpu(w, &own, &name);
                let node = NodeId::System(key);
                let first = incoming(&deps, key);
                // `run_if` on the system now decides about both: the sync asks, and the system follows.
                let mut conditions = std::mem::replace(
                    graph.systems.get_conditions_mut(key).unwrap(),
                    vec![follow(w, node)],
                );
                conditions.splice(0..0, gates(w));
                let f = sync_for(&own, nodes.len());
                let sync = add(
                    graph,
                    &mut deps,
                    &first,
                    &[key],
                    conditions,
                    move |w: &mut World| {
                        w.resource_mut::<Ran>().0.insert(node);
                        f(w);
                    },
                );
                let runs_every_step = !conditional.contains(&key);
                nodes.push((sync, cpu_node(name, &own, runs_every_step)));
            }
        }

        // The nodes that run before each node: every system it depends on, directly or not, that is also a node.
        let node_index_by_key: HashMap<SystemKey, usize> = nodes
            .iter()
            .enumerate()
            .map(|(node_index, (key, _))| (*key, node_index))
            .collect();
        for (key, node) in &mut nodes {
            let (mut visited, mut to_visit) = (HashSet::new(), vec![*key]);
            while let Some(visiting) = to_visit.pop() {
                for earlier in deps
                    .graph()
                    .neighbors_directed(visiting, graph::Direction::Incoming)
                {
                    if visited.insert(earlier) {
                        to_visit.push(earlier);
                        if let Some(earlier_index) = node_index_by_key.get(&earlier) {
                            node.runs_after.insert(*earlier_index);
                        }
                    }
                }
            }
        }
        let component_names = atoms
            .iter()
            .map(|c| (*c, short(&w.components().get_name(*c).unwrap().to_string())))
            .collect();
        let nodes = nodes.into_iter().map(|(_, node)| node).collect();
        w.resource_mut::<Gpu>().graph = GpuGraph::new(nodes, component_names);

        // Before and after everything
        let everything: Vec<SystemKey> = graph.systems.iter().map(|(key, ..)| key).collect();
        add(graph, &mut deps, &[], &everything, vec![], begin);
        add(graph, &mut deps, &everything, &[], vec![], end);
        w.insert_resource(known);
        Ok(())
    }
}

/// `Name<T>` for `a::b::Name<c::T>`
fn short(name: &str) -> String {
    name.split('<')
        .map(|p| p.rsplit("::").next().unwrap())
        .collect::<Vec<_>>()
        .join("<")
}
