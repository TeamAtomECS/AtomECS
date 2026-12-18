//! Where each value of an atom comes from when a kernel starts, and whether it goes back to memory at the end.
//!
//! A joined kernel keeps each value of an atom in a register while its functions run. A value is loaded from memory
//! first, unless the first function to use it is a clear ([clear_values](crate::clear::clear_values)): that sets it
//! for every atom that has it, without looking at what was there. Values that any function writes are stored.
//!
//! Only clears let a load be skipped. A function that merely happens to write a value before reading it is not
//! enough, as it may write only some of its fields.
//!
//! A value is stored only if something may read it later: its [RegisterScope](super::graph::RegisterScope) at the end
//! of the kernel, from the [GpuGraph](super::GpuGraph), is [Persisted](super::graph::RegisterScope::Persisted).
use super::graph::Kind;
use super::join::Data;
use std::collections::{BTreeMap, BTreeSet};

/// How a function uses one value of an atom
pub(super) struct ValueUse {
    pub value: Data,
    /// The function may read the value.
    pub reads: bool,
    /// The function may write the value.
    pub writes: bool,
}

/// How a function of a kernel uses the values of an atom
pub(super) struct FunctionUses {
    /// [Kind::PerAtomGpu] or [Kind::ClearValues]
    pub kind: Kind,
    pub values: Vec<ValueUse>,
}

/// What a kernel does with each value of an atom
#[derive(Debug, Default, PartialEq)]
pub(super) struct Plan {
    /// Loaded before the first function
    pub load: BTreeSet<Data>,
    /// Stored after the last function. A value that a clear set, rather than a load, is stored only for the atoms
    /// that the clear applied to: the index of the clear's function, whose condition guards the store.
    pub store: BTreeMap<Data, Option<usize>>,
    /// Written but not stored, as their register scope is [Kernel](super::graph::RegisterScope::Kernel)
    pub kernel_scoped: BTreeSet<Data>,
}

/// Plans the values of a kernel whose functions run in this order. `persisted`: the values whose register scope at
/// the end of the kernel is [Persisted](super::graph::RegisterScope::Persisted).
pub(super) fn plan(functions: &[FunctionUses], persisted: &BTreeSet<Data>) -> Plan {
    let mut plan = Plan::default();
    let mut cleared_by_function: BTreeMap<Data, usize> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for (function_index, function) in functions.iter().enumerate() {
        for value_use in &function.values {
            let value = value_use.value;
            if seen.insert(value) {
                if function.kind == Kind::ClearValues && value_use.writes && !value_use.reads {
                    cleared_by_function.insert(value, function_index);
                } else {
                    plan.load.insert(value);
                }
            }
            if value_use.writes {
                if persisted.contains(&value) {
                    plan.store
                        .insert(value, cleared_by_function.get(&value).copied());
                } else {
                    plan.kernel_scoped.insert(value);
                }
            }
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::Key;
    use std::any::TypeId;

    fn value<T: 'static>() -> Data {
        (Key::Atom(TypeId::of::<T>()), None)
    }

    fn value_use(value: Data, reads: bool, writes: bool) -> ValueUse {
        ValueUse {
            value,
            reads,
            writes,
        }
    }

    #[test]
    fn test_load_unless_cleared_first() {
        let (a, b, c) = (value::<u8>(), value::<u16>(), value::<u32>());
        let plan = plan(&functions(a, b, c), &BTreeSet::from([a, b, c]));
        assert_eq!(plan.load, BTreeSet::from([a, b]));
        assert_eq!(
            plan.store,
            BTreeMap::from([(a, None), (b, None), (c, Some(1))])
        );
        assert!(plan.kernel_scoped.is_empty());
    }

    #[test]
    fn test_store_only_what_is_persisted() {
        let (a, b, c) = (value::<u8>(), value::<u16>(), value::<u32>());
        let plan = plan(&functions(a, b, c), &BTreeSet::from([b]));
        assert_eq!(plan.load, BTreeSet::from([a, b]));
        assert_eq!(plan.store, BTreeMap::from([(b, None)]));
        assert_eq!(plan.kernel_scoped, BTreeSet::from([a, c]));
    }

    fn functions(a: Data, b: Data, c: Data) -> [FunctionUses; 4] {
        [
            // Reads `a`, and writes `b` without reading it: both are loaded.
            FunctionUses {
                kind: Kind::PerAtomGpu,
                values: vec![value_use(a, true, false), value_use(b, false, true)],
            },
            FunctionUses {
                kind: Kind::ClearValues,
                values: vec![value_use(c, false, true)],
            },
            // Adds to `c` after the clear.
            FunctionUses {
                kind: Kind::PerAtomGpu,
                values: vec![value_use(c, true, true)],
            },
            // A clear after `a` was used does not stop it being loaded.
            FunctionUses {
                kind: Kind::ClearValues,
                values: vec![value_use(a, false, true)],
            },
        ]
    }
}
