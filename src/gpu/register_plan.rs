//! Where each value of an atom comes from when a kernel starts, and whether it goes back to memory at the end.
//!
//! A joined kernel keeps each value of an atom in a register while its functions run. A value is loaded from memory
//! first, unless the first function to use it is a clear ([clear_values](crate::clear::clear_values)): that sets it
//! for every atom that has it, without looking at what was there. Values that any function writes are stored.
//!
//! Only clears let a load be skipped. A function that merely happens to write a value before reading it is not
//! enough, as it may write only some of its fields.
//!
//! A value that is cleared before anything else uses it, and that nothing reads after this kernel before it is
//! cleared again, need not be stored either. The caller says which values nothing reads after this kernel.
use super::join::Data;
use std::collections::{BTreeMap, BTreeSet};

/// How one function uses the values of an atom.
pub(super) struct Uses {
    /// Each value, and whether the function reads it and writes it
    pub values: Vec<(Data, bool, bool)>,
    /// The function is a clear.
    pub clear: bool,
}

/// What a kernel does with each value of an atom.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Plan {
    /// Loaded before the first function
    pub load: BTreeSet<Data>,
    /// Stored after the last function. Values that a clear set instead of loading are stored only for atoms that the
    /// clear applied to, so the function, by its index, whose condition guards the store.
    pub store: BTreeMap<Data, Option<usize>>,
    /// Written, but not stored: cleared first, and in `unread`
    pub dropped: BTreeSet<Data>,
}

/// Plans the values of a kernel whose functions run in this order. `unread`: values that nothing reads after this
/// kernel, until they are next cleared.
pub(super) fn plan(functions: &[Uses], unread: &BTreeSet<Data>) -> Plan {
    let mut plan = Plan::default();
    let mut cleared_by = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for (i, f) in functions.iter().enumerate() {
        for &(d, read, write) in &f.values {
            if seen.insert(d) {
                if f.clear && write && !read {
                    cleared_by.insert(d, i);
                } else {
                    plan.load.insert(d);
                }
            }
            if write {
                if cleared_by.contains_key(&d) && unread.contains(&d) {
                    plan.dropped.insert(d);
                } else {
                    plan.store.insert(d, cleared_by.get(&d).copied());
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

    #[test]
    fn test_load_unless_cleared_first() {
        let (a, b, c) = (value::<u8>(), value::<u16>(), value::<u32>());
        let plan = plan(&uses(a, b, c), &BTreeSet::new());
        assert_eq!(plan.load, BTreeSet::from([a, b]));
        assert_eq!(
            plan.store,
            BTreeMap::from([(a, None), (b, None), (c, Some(1))])
        );
        assert!(plan.dropped.is_empty());
    }

    #[test]
    fn test_store_unless_cleared_first_and_unread() {
        let (a, b, c) = (value::<u8>(), value::<u16>(), value::<u32>());
        // `a` is cleared, but after it was used, so it is stored.
        let plan = plan(&uses(a, b, c), &BTreeSet::from([a, c]));
        assert_eq!(plan.store, BTreeMap::from([(a, None), (b, None)]));
        assert_eq!(plan.dropped, BTreeSet::from([c]));
    }

    fn uses(a: Data, b: Data, c: Data) -> [Uses; 4] {
        [
            // Reads `a`, and writes `b` without reading it: both are loaded.
            Uses {
                values: vec![(a, true, false), (b, false, true)],
                clear: false,
            },
            Uses {
                values: vec![(c, false, true)],
                clear: true,
            },
            // Adds to `c` after the clear.
            Uses {
                values: vec![(c, true, true)],
                clear: false,
            },
            // A clear after `a` was used does not stop it being loaded.
            Uses {
                values: vec![(a, false, true)],
                clear: true,
            },
        ]
    }
}
