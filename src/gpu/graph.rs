//! The order in which a step uses each value of the atoms, built from the schedule by [SyncPass](super::sync::SyncPass).
//!
//! Each node is a `#[per_atom]` function or a CPU system that looks at atoms (which a sync comes before). When a
//! kernel ends, the graph says which of the values it wrote anything may read later: in this step, or in the next if
//! the value carries over between steps. Only those need to be stored.
//!
//! Run conditions make the graph say what *may* happen. A function or CPU system that may run counts as a reader, and
//! a clear counts only if it runs every step. Systems that are not ordered relative to each other may run either way
//! round.
use bevy::ecs::component::ComponentId;
use std::collections::{BTreeSet, HashMap};
use std::fmt;

/// What a node is
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// A `#[per_atom]` function. `clear`: [clear_values](crate::clear::clear_values), which sets its value without
    /// looking at it.
    Function { clear: bool },
    /// A CPU system or condition, before which comes a sync. `everything`: it may look at anything.
    Cpu { everything: bool },
}

/// A function or CPU system of the step
#[derive(Clone, Debug)]
pub(super) struct Node {
    pub name: String,
    pub kind: Kind,
    /// Components of atoms that it reads or writes
    pub uses: BTreeSet<ComponentId>,
    /// The nodes that run before it, if they run at all
    pub after: BTreeSet<usize>,
    /// Runs every step: it has no run conditions, nor does any set it is in.
    pub always: bool,
}

/// Where the GPU is in a step, when a kernel ends
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum At {
    /// Just before this node
    Before(usize),
    /// At the end of the step
    End,
    /// Outside the schedule, as for [sync](super::sync())
    Outside,
}

/// See the module.
#[derive(Clone, Debug, Default)]
pub struct GpuGraph {
    nodes: Vec<Node>,
    /// Names of components, for showing the graph
    names: HashMap<ComponentId, String>,
    /// [Self::read_after] for every place a kernel can end and every component used, worked out once, as each step
    /// asks
    answers: HashMap<(At, ComponentId, bool), bool>,
}

impl GpuGraph {
    pub(super) fn new(nodes: Vec<Node>, names: HashMap<ComponentId, String>) -> Self {
        let mut g = Self {
            nodes,
            names,
            answers: HashMap::new(),
        };
        let used: BTreeSet<ComponentId> = g
            .nodes
            .iter()
            .flat_map(|n| n.uses.iter().copied())
            .collect();
        let places = (0..g.nodes.len())
            .filter(|&n| matches!(g.nodes[n].kind, Kind::Cpu { .. }))
            .map(At::Before)
            .chain([At::End])
            .collect::<Vec<_>>();
        for at in places {
            for &c in &used {
                for linked in [false, true] {
                    let answer = g.find_read_after(at, c, linked);
                    g.answers.insert((at, c, linked), answer);
                }
            }
        }
        g
    }

    fn uses(&self, n: usize, c: ComponentId) -> bool {
        self.nodes[n].uses.contains(&c) || self.nodes[n].kind == Kind::Cpu { everything: true }
    }

    /// `n` may look at the value of `c`. A clear sets it without looking, even if it does not run every step.
    fn reads(&self, n: usize, c: ComponentId) -> bool {
        self.uses(n, c) && self.nodes[n].kind != Kind::Function { clear: true }
    }

    /// `n` clears `c` in every step.
    fn clears(&self, n: usize, c: ComponentId) -> bool {
        let x = &self.nodes[n];
        x.kind == Kind::Function { clear: true } && x.always && x.uses.contains(&c)
    }

    /// `a` runs before `b`.
    fn before(&self, a: usize, b: usize) -> bool {
        self.nodes[b].after.contains(&a)
    }

    /// The value of `c` from the step before is never read: a clear that runs every step comes before everything that
    /// may read it.
    pub(super) fn step_local(&self, c: ComponentId) -> bool {
        let n = self.nodes.len();
        (0..n).filter(|&k| self.clears(k, c)).any(|k| {
            (0..n)
                .filter(|&m| self.reads(m, c))
                .all(|m| m == k || self.before(k, m))
        })
    }

    /// Something may read `c` after `at`, before it is next cleared: later in this step, or in the next if it carries
    /// over. `linked`: values of an atom for each laser, which are written before they are read in every step.
    pub(super) fn read_after(&self, at: At, c: ComponentId, linked: bool) -> bool {
        match self.answers.get(&(at, c, linked)) {
            Some(a) => *a,
            None => self.find_read_after(at, c, linked),
        }
    }

    fn find_read_after(&self, at: At, c: ComponentId, linked: bool) -> bool {
        let p = match at {
            At::Outside => return true,
            At::End => None,
            At::Before(p) => Some(p),
        };
        if !linked && !self.step_local(c) {
            return true;
        }
        let Some(p) = p else { return false };
        let n = self.nodes.len();
        // A clear at or after `p`, and before `m`, sets the value that `m` sees.
        let shielded = |m: usize| {
            !linked
                && (0..n).any(|k| {
                    self.clears(k, c)
                        && (k == p || self.before(p, k))
                        && (k == m || self.before(k, m))
                })
        };
        (0..n)
            .filter(|&m| self.reads(m, c) && !self.before(m, p))
            .any(|m| !shielded(m))
    }

    /// A CPU system may look at `c`.
    pub(super) fn on_cpu(&self, c: ComponentId) -> bool {
        (0..self.nodes.len())
            .any(|n| matches!(self.nodes[n].kind, Kind::Cpu { .. }) && self.uses(n, c))
    }
}

/// Lists the nodes, each after those it follows, with what each uses.
impl fmt::Display for GpuGraph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A node follows fewer nodes than any node that follows it.
        let mut order: Vec<usize> = (0..self.nodes.len()).collect();
        order.sort_by_key(|&n| (self.nodes[n].after.len(), n));
        for n in order {
            let x = &self.nodes[n];
            let kind = match x.kind {
                Kind::Function { clear: true } => "clear",
                Kind::Function { clear: false } => "function",
                Kind::Cpu { everything: true } => "cpu, everything",
                Kind::Cpu { everything: false } => "cpu",
            };
            let mut uses: Vec<&str> = x
                .uses
                .iter()
                .map(|c| self.names.get(c).map_or("?", |s| s.as_str()))
                .collect();
            uses.sort();
            let sometimes = if x.always { "" } else { ", sometimes" };
            writeln!(
                f,
                "{n}: {} ({kind}{sometimes}): {}",
                x.name,
                uses.join(", ")
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(kind: Kind, uses: &[usize], after: &[usize]) -> Node {
        Node {
            name: String::new(),
            kind,
            uses: uses.iter().map(|&c| ComponentId::new(c)).collect(),
            after: after.iter().copied().collect(),
            always: true,
        }
    }

    const F: Kind = Kind::Function { clear: false };
    const CLEAR: Kind = Kind::Function { clear: true };
    const CPU: Kind = Kind::Cpu { everything: false };

    fn graph(nodes: Vec<Node>) -> GpuGraph {
        GpuGraph::new(nodes, HashMap::new())
    }

    #[test]
    fn test_step_local() {
        let c = ComponentId::new(0);
        // Cleared, then used
        assert!(graph(vec![node(CLEAR, &[0], &[]), node(F, &[0], &[0])]).step_local(c));
        // Used, then cleared: the next step's use sees it.
        assert!(!graph(vec![node(F, &[0], &[]), node(CLEAR, &[0], &[0])]).step_local(c));
        // A use that may come before the clear
        assert!(!graph(vec![node(CLEAR, &[0], &[]), node(CPU, &[0], &[])]).step_local(c));
        // A clear that may not run
        let mut g = vec![node(CLEAR, &[0], &[]), node(F, &[0], &[0])];
        g[0].always = false;
        assert!(!graph(g).step_local(c));
        // Something that may look at everything, in any order
        let everything = Kind::Cpu { everything: true };
        assert!(!graph(vec![node(CLEAR, &[0], &[]), node(everything, &[], &[])]).step_local(c));
    }

    #[test]
    fn test_read_after() {
        let c = ComponentId::new(0);
        // 0 clears, 1 adds, then the CPU looks (2), then 3 adds more, and 4 clears again for 5.
        let g = graph(vec![
            node(CLEAR, &[0], &[]),
            node(F, &[0], &[0]),
            node(CPU, &[0], &[0, 1]),
            node(F, &[0], &[0, 1, 2]),
            node(CLEAR, &[0], &[0, 1, 2, 3]),
            node(F, &[0], &[0, 1, 2, 3, 4]),
        ]);
        // Before the CPU looks, and before 3 adds to what 1 made
        assert!(g.read_after(At::Before(2), c, false));
        // Before the second clear, nothing reads what came before.
        assert!(!g.read_after(At::Before(4), c, false));
        // Cleared each step before it is used
        assert!(!g.read_after(At::End, c, false));
        assert!(g.read_after(At::Outside, c, false));

        // Carried over to the next step
        let g = graph(vec![node(F, &[0], &[]), node(CPU, &[1], &[0])]);
        assert!(g.read_after(At::End, c, false));
        assert!(!g.on_cpu(c));
        assert!(g.on_cpu(ComponentId::new(1)));
    }

    #[test]
    fn test_read_after_linked() {
        let c = ComponentId::new(0);
        // Linked values are written before they are read, so only later uses in the step count.
        let g = graph(vec![
            node(F, &[0], &[]),
            node(CPU, &[1], &[0]),
            node(F, &[0], &[0, 1]),
            node(CPU, &[2], &[0, 1, 2]),
        ]);
        assert!(g.read_after(At::Before(1), c, true));
        assert!(!g.read_after(At::Before(3), c, true));
        assert!(!g.read_after(At::End, c, true));
    }
}
