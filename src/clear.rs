//! Components which are cleared at the start of each step, before systems accumulate into them.
//!
//! A system that clears a component is written once, as [clear_values]`::<T>`, rather than once for each component.
//! That makes clearing something a schedule can recognise: a value cleared by [clear_values] cannot depend on what
//! was there before.
//!
//! ```
//! use atomecs::clear::{clear_values, Clearable};
//! use bevy::prelude::*;
//!
//! #[derive(Component, Default, Clearable)]
//! struct Heat(f64);
//!
//! let mut app = App::new();
//! app.insert_resource(atomecs::integrator::AtomECSBatchStrategy::default());
//! app.add_systems(Update, clear_values::<Heat>);
//! ```
use crate::integrator::AtomECSBatchStrategy;
use bevy::ecs::component::Mutable;
use bevy::prelude::*;

/// A component with a value it is cleared to.
pub trait Clearable {
    /// The value to clear to. It takes no `self`, so it cannot depend on the value being cleared.
    fn cleared() -> Self;
}

/// Derives [Clearable] for a type cleared to its [Default].
pub use atomecs_macros::Clearable;

/// Sets every `T` to [Clearable::cleared].
pub fn clear_values<T: Component<Mutability = Mutable> + Clearable>(
    mut query: Query<&mut T>,
    batch_strategy: Res<AtomECSBatchStrategy>,
) {
    query
        .par_iter_mut()
        .batching_strategy(batch_strategy.0.clone())
        .for_each(|mut value| *value = T::cleared());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::marker::PhantomData;

    #[derive(Component, Default, Clearable, PartialEq, Debug)]
    struct Total<T: Send + Sync + 'static> {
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
            .spawn(Total::<u8> {
                value: 2.0,
                marker: PhantomData,
            })
            .id();
        app.update();
        assert_eq!(app.world().get::<Total<u8>>(a), Some(&Total::default()));
    }

    #[derive(Component, PartialEq, Debug)]
    struct Counter(u32);
    impl Clearable for Counter {
        fn cleared() -> Self {
            Counter(7)
        }
    }

    #[test]
    fn test_clear_values() {
        let mut app = App::new();
        app.insert_resource(AtomECSBatchStrategy::default());
        app.add_systems(Update, clear_values::<Counter>);
        let a = app.world_mut().spawn(Counter(3)).id();
        let b = app.world_mut().spawn(Counter(0)).id();
        app.update();
        assert_eq!(app.world().get::<Counter>(a), Some(&Counter(7)));
        assert_eq!(app.world().get::<Counter>(b), Some(&Counter(7)));
    }
}
