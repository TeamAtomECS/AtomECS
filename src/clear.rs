//! Components which are cleared at the start of each step, before systems accumulate into them.
//!
//! A system that clears a component is written once, as [clear_values]`::<T>`, rather than once for each component.
//! That makes clearing something a schedule can recognise: a value cleared by [clear_values] cannot depend on what
//! was there before.
//!
//! ```
//! use atomecs::clear::{clear_values, Clearable};
//! use atomecs::gpu_component;
//! use bevy::prelude::*;
//!
//! #[gpu_component]
//! #[derive(Component, Clone, Copy, Default, Clearable)]
//! struct Heat {
//!     joules: f64,
//! }
//!
//! let mut app = App::new();
//! app.insert_resource(atomecs::integrator::AtomECSBatchStrategy::default());
//! app.add_systems(Update, clear_values::<Heat>);
//! ```
pub use atomecs_kernels::clear::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atom::Atom;
    use crate::integrator::AtomECSBatchStrategy;
    use bevy::prelude::*;
    use std::marker::PhantomData;

    #[crate::gpu_component]
    #[derive(Component, Clone, Copy, PartialEq, Debug)]
    struct Counter {
        value: f64,
    }
    impl Clearable for Counter {
        fn cleared() -> Self {
            Counter { value: 7.0 }
        }
    }

    #[test]
    fn test_clear_values() {
        let mut app = App::new();
        app.insert_resource(AtomECSBatchStrategy::default());
        app.add_systems(Update, clear_values::<Counter>);
        let a = app.world_mut().spawn((Atom, Counter { value: 3.0 })).id();
        app.update();
        assert_eq!(app.world().get::<Counter>(a), Some(&Counter { value: 7.0 }));
    }

    #[crate::gpu_component]
    #[derive(Component, Clone, Copy, Default, Clearable, PartialEq, Debug)]
    struct Total<T: Send + Sync + Copy + Default + 'static> {
        value: f64,
        marker: PhantomData<T>,
    }

    #[test]
    fn test_derive_clearable() {
        let mut app = App::new();
        app.insert_resource(AtomECSBatchStrategy::default());
        app.add_systems(Update, clear_values::<Total<u8>>);
        let a = app
            .world_mut()
            .spawn((
                Atom,
                Total::<u8> {
                    value: 2.0,
                    marker: PhantomData,
                },
            ))
            .id();
        app.update();
        assert_eq!(app.world().get::<Total<u8>>(a), Some(&Total::default()));
    }
}
