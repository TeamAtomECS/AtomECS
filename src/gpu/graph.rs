//! The systems of a step that use components of atoms, in the order the schedule runs them, and what that order means
//! for the values a GPU kernel holds in registers.
//!
//! A kernel holds each value of an atom in a register while its functions run. When the kernel ends, the value must
//! be stored to memory only if something may read it before it is next set: a later kernel or CPU system in the same
//! step, or something in the next step. The [GpuGraph] answers that question for each component, as a
//! [RegisterScope].
//!
//! The schedule says what *may* happen, not what will:
//! - A system with run conditions may run, so if it reads a value, that counts as a read.
//! - A [clear_values](crate::clear::clear_values) system only counts as setting its value if it runs in every step.
//! - Two systems that the schedule does not order may run either way round, so each may come after the other.
use bevy::ecs::component::ComponentId;
use std::collections::{BTreeSet, HashMap};
use std::fmt;

/// What kind of system a node of the [GpuGraph] is
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// A `#[per_atom]` system that runs on the GPU. It may read and write the components it uses.
    PerAtomGpu,
    /// A [clear_values](crate::clear::clear_values) system. It sets its component for every atom that has it, without
    /// reading what was there before.
    ClearValues,
    /// A system or run condition that runs on the CPU and uses components of atoms. A sync comes before it.
    Cpu,
    /// An exclusive system, which takes `&mut World` and runs on the CPU. Nothing tells what it uses, so it may read or
    /// write any component of atoms. A sync comes before it.
    WorldCpu,
}

/// How many values a component of atoms has for each atom, in the terms of `#[per_atom]` arguments
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum PerAtomValueKind {
    /// One value for each atom
    Atom,
    /// One value for each atom and each laser, or other entity that the atom is linked to: `Linked<T, N>`
    Linked,
}

/// What happens to a value in a register of a kernel when the kernel ends
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RegisterScope {
    /// Stored to memory, as a later kernel, a CPU system, or the next step may read it
    Persisted,
    /// Not stored: it lives only while the kernel runs, as nothing reads it before it is next set
    Kernel,
}

/// Where in the step a kernel ends
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum KernelEnd {
    /// At the sync just before the CPU node with this index
    BeforeNode(usize),
    /// At the end of the step, after every node
    EndOfStep,
    /// Outside the schedule, as for [sync](super::sync()). Anything may read any value afterwards.
    OutsideSchedule,
}

/// A system of the step that uses components of atoms
#[derive(Clone, Debug)]
pub(super) struct Node {
    /// The name of the system, for showing the graph
    pub name: String,
    pub kind: Kind,
    /// Components of atoms that it may read or write. Empty for [Kind::WorldCpu], which may use any.
    pub components: BTreeSet<ComponentId>,
    /// Indices of the nodes that run before this one in each step in which both run
    pub runs_after: BTreeSet<usize>,
    /// It runs in every step: neither it nor any set it is in has run conditions.
    pub runs_every_step: bool,
}

/// The systems of one step that use components of atoms, in the order that the schedule runs them, and how many values
/// each component has.
///
/// The GPU backend builds the nodes once, when the schedule is built: each `#[per_atom]` system, and each CPU system
/// or run condition that a sync comes before, with the components it uses and the nodes ordered before it. It records
/// whether each component has one value per atom, or one per atom and laser (`Linked<T, N>`), when it first sees a
/// `#[per_atom]` system use the component, which is before any kernel that uses it ends.
///
/// When a kernel ends, the graph says which of the values the kernel wrote must be stored to memory, as something may
/// read them later, and which can stay in registers. Its `Display` lists the nodes in an order they may run in, with
/// the components each uses.
#[derive(Clone, Debug, Default)]
pub struct GpuGraph {
    nodes: Vec<Node>,
    /// The name of each component of atoms, for showing the graph
    component_names: HashMap<ComponentId, String>,
    /// The [PerAtomValueKind] of each component that the GPU backend has seen a `#[per_atom]` system use
    value_kinds: HashMap<ComponentId, PerAtomValueKind>,
    /// The [RegisterScope] of each component in `value_kinds`, for each place within the schedule that a kernel can
    /// end. The nodes do not change once built, and every kernel asks about each value it writes, so the scopes are
    /// worked out when a component's value kind is recorded rather than each time.
    register_scopes: HashMap<(KernelEnd, ComponentId), RegisterScope>,
}

impl GpuGraph {
    pub(super) fn new(nodes: Vec<Node>, component_names: HashMap<ComponentId, String>) -> Self {
        Self {
            nodes,
            component_names,
            value_kinds: HashMap::new(),
            register_scopes: HashMap::new(),
        }
    }

    /// Records how many values `c` has, and works out its register scopes.
    pub(super) fn record_value_kind(&mut self, c: ComponentId, value_kind: PerAtomValueKind) {
        if self.value_kinds.insert(c, value_kind) == Some(value_kind) {
            return;
        }
        let kernel_ends: Vec<KernelEnd> = (0..self.nodes.len())
            .filter(|&node_index| matches!(self.nodes[node_index].kind, Kind::Cpu | Kind::WorldCpu))
            .map(KernelEnd::BeforeNode)
            .chain([KernelEnd::EndOfStep])
            .collect();
        for kernel_end in kernel_ends {
            let scope = self.compute_scope_of_register(kernel_end, c, value_kind);
            self.register_scopes.insert((kernel_end, c), scope);
        }
    }

    /// Whether a kernel that ends at `kernel_end` must store the value of `c` that it wrote. A component whose value
    /// kind has not been recorded is always stored.
    pub(super) fn get_scope_of_register(
        &self,
        kernel_end: KernelEnd,
        c: ComponentId,
    ) -> RegisterScope {
        if let Some(scope) = self.register_scopes.get(&(kernel_end, c)) {
            return *scope;
        }
        match self.value_kinds.get(&c) {
            Some(value_kind) => self.compute_scope_of_register(kernel_end, c, *value_kind),
            None => RegisterScope::Persisted,
        }
    }

    /// Some CPU system may read `c`.
    pub(super) fn may_be_read_on_cpu(&self, c: ComponentId) -> bool {
        (0..self.nodes.len()).any(|node_index| {
            matches!(self.nodes[node_index].kind, Kind::Cpu | Kind::WorldCpu)
                && self.node_uses(node_index, c)
        })
    }

    fn compute_scope_of_register(
        &self,
        kernel_end: KernelEnd,
        c: ComponentId,
        value_kind: PerAtomValueKind,
    ) -> RegisterScope {
        let end_index = match kernel_end {
            KernelEnd::OutsideSchedule => return RegisterScope::Persisted,
            KernelEnd::EndOfStep => None,
            KernelEnd::BeforeNode(node_index) => Some(node_index),
        };
        // Every step writes linked values before it reads them, so the next step never reads them. Values of atoms
        // are only set afresh in every step by a clear.
        let set_afresh_each_step = match value_kind {
            PerAtomValueKind::Linked => true,
            PerAtomValueKind::Atom => self.cleared_before_read_every_step(c),
        };
        if !set_afresh_each_step {
            return RegisterScope::Persisted;
        }
        let Some(end_index) = end_index else {
            return RegisterScope::Kernel;
        };
        // A clear that runs after the kernel ends, and before the reader, sets the value that the reader sees.
        let cleared_before = |reader_index: usize| {
            value_kind == PerAtomValueKind::Atom
                && (0..self.nodes.len()).any(|clear_index| {
                    self.node_clears_every_step(clear_index, c)
                        && (clear_index == end_index || self.runs_before(end_index, clear_index))
                        && (clear_index == reader_index
                            || self.runs_before(clear_index, reader_index))
                })
        };
        let read_later = (0..self.nodes.len())
            .filter(|&reader_index| {
                self.node_may_read(reader_index, c) && !self.runs_before(reader_index, end_index)
            })
            .any(|reader_index| !cleared_before(reader_index));
        match read_later {
            true => RegisterScope::Persisted,
            false => RegisterScope::Kernel,
        }
    }

    /// A clear that runs in every step comes before everything that may read `c`, so the value of `c` from the step
    /// before is never read.
    fn cleared_before_read_every_step(&self, c: ComponentId) -> bool {
        (0..self.nodes.len())
            .filter(|&clear_index| self.node_clears_every_step(clear_index, c))
            .any(|clear_index| {
                (0..self.nodes.len())
                    .filter(|&reader_index| self.node_may_read(reader_index, c))
                    .all(|reader_index| self.runs_before(clear_index, reader_index))
            })
    }

    /// The node with this index may read or write `c`.
    fn node_uses(&self, node_index: usize, c: ComponentId) -> bool {
        let node = &self.nodes[node_index];
        node.kind == Kind::WorldCpu || node.components.contains(&c)
    }

    /// The node with this index may read the value of `c`. A clear sets it without reading it.
    fn node_may_read(&self, node_index: usize, c: ComponentId) -> bool {
        self.nodes[node_index].kind != Kind::ClearValues && self.node_uses(node_index, c)
    }

    /// The node with this index clears `c` in every step.
    fn node_clears_every_step(&self, node_index: usize, c: ComponentId) -> bool {
        let node = &self.nodes[node_index];
        node.kind == Kind::ClearValues && node.runs_every_step && node.components.contains(&c)
    }

    /// The node with index `earlier_index` runs before the node with index `later_index`, in each step in which both
    /// run.
    fn runs_before(&self, earlier_index: usize, later_index: usize) -> bool {
        self.nodes[later_index].runs_after.contains(&earlier_index)
    }
}

/// Lists the nodes in an order they may run in, each with its kind and the components it uses.
impl fmt::Display for GpuGraph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A node runs after fewer nodes than any node that runs after it.
        let mut order: Vec<usize> = (0..self.nodes.len()).collect();
        order.sort_by_key(|&node_index| (self.nodes[node_index].runs_after.len(), node_index));
        for node_index in order {
            let node = &self.nodes[node_index];
            let kind = match node.kind {
                Kind::PerAtomGpu => "per-atom GPU",
                Kind::ClearValues => "clear values",
                Kind::Cpu => "CPU",
                Kind::WorldCpu => "CPU, whole world",
            };
            let mut components: Vec<String> = node
                .components
                .iter()
                .map(|c| {
                    let name = self
                        .component_names
                        .get(c)
                        .map_or("?", |name| name.as_str());
                    match self.value_kinds.get(c) {
                        Some(PerAtomValueKind::Atom) => name.to_string(),
                        Some(PerAtomValueKind::Linked) => format!("{name} (linked)"),
                        None => format!("{name} (not yet used by a per-atom system)"),
                    }
                })
                .collect();
            components.sort();
            let every_step = match node.runs_every_step {
                true => "",
                false => ", not every step",
            };
            writeln!(
                f,
                "{node_index}: {} ({kind}{every_step}): {}",
                node.name,
                components.join(", ")
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PerAtomValueKind::{Atom, Linked};
    use RegisterScope::{Kernel, Persisted};

    fn node(kind: Kind, components: &[usize], runs_after: &[usize]) -> Node {
        Node {
            name: String::new(),
            kind,
            components: components.iter().map(|&c| ComponentId::new(c)).collect(),
            runs_after: runs_after.iter().copied().collect(),
            runs_every_step: true,
        }
    }

    fn graph(nodes: Vec<Node>, value_kind: PerAtomValueKind) -> GpuGraph {
        let mut graph = GpuGraph::new(nodes, HashMap::new());
        graph.record_value_kind(ComponentId::new(0), value_kind);
        graph
    }

    #[test]
    fn test_cleared_before_read_every_step() {
        use Kind::{ClearValues, Cpu, PerAtomGpu, WorldCpu};
        let c = ComponentId::new(0);
        let cleared = |nodes| graph(nodes, Atom).cleared_before_read_every_step(c);
        // Cleared, then used
        assert!(cleared(vec![
            node(ClearValues, &[0], &[]),
            node(PerAtomGpu, &[0], &[0])
        ]));
        // Used, then cleared: the next step's use sees it.
        assert!(!cleared(vec![
            node(PerAtomGpu, &[0], &[]),
            node(ClearValues, &[0], &[0])
        ]));
        // A use that may come before the clear
        assert!(!cleared(vec![
            node(ClearValues, &[0], &[]),
            node(Cpu, &[0], &[])
        ]));
        // A clear that may not run
        let mut nodes = vec![node(ClearValues, &[0], &[]), node(PerAtomGpu, &[0], &[0])];
        nodes[0].runs_every_step = false;
        assert!(!cleared(nodes));
        // An exclusive system, in any order
        assert!(!cleared(vec![
            node(ClearValues, &[0], &[]),
            node(WorldCpu, &[], &[])
        ]));
    }

    #[test]
    fn test_get_scope_of_register() {
        use Kind::{ClearValues, Cpu, PerAtomGpu};
        let c = ComponentId::new(0);
        // 0 clears, 1 adds, then the CPU reads (2), then 3 adds more, and 4 clears again for 5.
        let g = graph(
            vec![
                node(ClearValues, &[0], &[]),
                node(PerAtomGpu, &[0], &[0]),
                node(Cpu, &[0], &[0, 1]),
                node(PerAtomGpu, &[0], &[0, 1, 2]),
                node(ClearValues, &[0], &[0, 1, 2, 3]),
                node(PerAtomGpu, &[0], &[0, 1, 2, 3, 4]),
            ],
            Atom,
        );
        // Before the CPU reads, and before 3 adds to what 1 made
        assert_eq!(
            g.get_scope_of_register(KernelEnd::BeforeNode(2), c),
            Persisted
        );
        // Before the second clear, nothing reads what came before.
        assert_eq!(g.get_scope_of_register(KernelEnd::BeforeNode(4), c), Kernel);
        // Cleared each step before it is read
        assert_eq!(g.get_scope_of_register(KernelEnd::EndOfStep, c), Kernel);
        assert_eq!(
            g.get_scope_of_register(KernelEnd::OutsideSchedule, c),
            Persisted
        );

        // Carried over to the next step
        let g = graph(
            vec![node(PerAtomGpu, &[0], &[]), node(Cpu, &[1], &[0])],
            Atom,
        );
        assert_eq!(g.get_scope_of_register(KernelEnd::EndOfStep, c), Persisted);
        assert!(!g.may_be_read_on_cpu(c));
        assert!(g.may_be_read_on_cpu(ComponentId::new(1)));

        // A component whose value kind is not known is always stored.
        assert_eq!(
            g.get_scope_of_register(KernelEnd::EndOfStep, ComponentId::new(1)),
            Persisted
        );
    }

    #[test]
    fn test_get_scope_of_register_linked() {
        use Kind::{Cpu, PerAtomGpu};
        let c = ComponentId::new(0);
        // Only later reads in the same step count.
        let g = graph(
            vec![
                node(PerAtomGpu, &[0], &[]),
                node(Cpu, &[1], &[0]),
                node(PerAtomGpu, &[0], &[0, 1]),
                node(Cpu, &[2], &[0, 1, 2]),
            ],
            Linked,
        );
        assert_eq!(
            g.get_scope_of_register(KernelEnd::BeforeNode(1), c),
            Persisted
        );
        assert_eq!(g.get_scope_of_register(KernelEnd::BeforeNode(3), c), Kernel);
        assert_eq!(g.get_scope_of_register(KernelEnd::EndOfStep, c), Kernel);
    }
}
