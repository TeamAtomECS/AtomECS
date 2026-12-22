//! Support for `#[per_atom]`. See the module of the same name in `atomecs` for how to use it.

pub use crate::random::Random;
pub use atomecs_macros::{gpu_component, per_atom};

/// Used by the GPU kernels that `#[per_atom]` makes.
#[doc(hidden)]
pub mod __kernel {
    pub use crate::field::Field;
    pub use crate::real::{Always, Pack, Stored};
    pub use atomecs_macros::{alias, module};
    #[cfg(target_arch = "spirv")]
    pub use spirv_std;
}

#[cfg(not(target_arch = "spirv"))]
pub use host::*;

#[cfg(not(target_arch = "spirv"))]
mod host {
    use bevy::prelude::*;
    use serde::{Deserialize, Serialize};
    use std::fmt;

    /// Holds one value for each of up to `N` other entities, such as lasers. See [crate::per_atom].
    ///
    /// The position of a value is given by the [OtherIndex] of the entity, e.g. the
    /// [LaserIndex](crate::laser::index::LaserIndex) of a laser.
    #[derive(Component, Clone, Copy, Debug, Serialize, Deserialize)]
    #[serde(bound(serialize = "T: Serialize", deserialize = "T: Deserialize<'de>"))]
    pub struct Linked<T: PerOther, const N: usize> {
        #[serde(with = "serde_arrays")]
        pub contents: [T; N],
    }
    impl<T: PerOther, const N: usize> Default for Linked<T, N> {
        fn default() -> Self {
            Linked {
                contents: [T::default(); N],
            }
        }
    }
    /// Writes every value, each followed by a comma.
    impl<T: PerOther + fmt::Display, const N: usize> fmt::Display for Linked<T, N> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.contents.iter().try_for_each(|x| write!(f, "{},", x))
        }
    }
    /// A value that belongs to an atom and another entity. The default is used for entities that do not exist.
    pub trait PerOther: Copy + Default + Send + Sync + 'static {
        /// The component that numbers these entities, e.g. [LaserIndex](crate::laser::index::LaserIndex).
        type Index: OtherIndex;
    }

    /// Numbers the entities of one kind, such as lasers.
    pub trait OtherIndex: Component {
        fn index(&self) -> usize;
    }

    /// Sets all linked values to their default.
    ///
    /// Systems do not write to the values of a laser that no longer exists, or no longer matches. Run this whenever
    /// [others_changed], so that no old values are left behind.
    ///
    /// Does nothing with the GPU backend, whose kernels never keep linked values from one step to the next.
    pub fn reset_linked<T: PerOther, const N: usize>(
        mut query: Query<&mut Linked<T, N>>,
        batch_strategy: Res<crate::integrator::AtomECSBatchStrategy>,
        gpu: Option<Res<crate::record::GpuQueue>>,
    ) {
        if gpu.is_some() {
            return;
        }
        query
            .par_iter_mut()
            .batching_strategy(batch_strategy.0.clone())
            .for_each(|mut linked| *linked = Linked::default());
    }

    /// A run condition. True if the indices in use differ from those in the previous step. Only includes entities with a `Marker`.
    pub fn others_changed<I: OtherIndex, Marker: Component>(
        others: Query<&I, With<Marker>>,
        mut previous: Local<Vec<usize>>,
    ) -> bool {
        let mut indices: Vec<_> = others.iter().map(OtherIndex::index).collect();
        indices.sort_unstable();
        let changed = *previous != indices;
        *previous = indices;
        changed
    }

    /// Used by the code which `#[per_atom]` generates.
    #[doc(hidden)]
    pub mod __macro {
        pub use super::{Linked, OtherIndex, PerOther};
        pub use crate::atom::{Atom, AtomNumber};
        pub use crate::field::{version as field_version, Field, Grid};
        pub use crate::gpu_data::GpuData;
        pub use crate::integrator::AtomECSBatchStrategy;
        pub use crate::random::{stream, RandomSource};
        pub use crate::record::{short_name, Arg, AtomFilter, Clears, GpuQueue, Over, Stage};
        pub use bevy::ecs::component::{Component, Mutable};
        pub use bevy::ecs::query::ArchetypeFilter;
        pub use bevy::prelude::{Entity, Query, Ref, Res, With, Without};

        pub fn index_below<I: OtherIndex, const N: usize>(other: &I) -> usize {
            let index = other.index();
            assert!(
                index < N,
                "An entity has index {} in `{}`, but there is only room for {}. Increase `N`.",
                index,
                std::any::type_name::<I>(),
                N
            );
            index
        }
    }
}
