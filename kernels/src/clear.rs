//! Components which are cleared at the start of each step, before systems accumulate into them.
//!
//! A system that clears a component is written once, as [clear_values]`::<T>`, rather than once for each component.
//! That makes clearing something a schedule can recognise: a value cleared by [clear_values] cannot depend on what
//! was there before.
use crate::per_atom::per_atom;

/// A component with a value it is cleared to.
pub trait Clearable {
    /// The value to clear to. It takes no `self`, so it cannot depend on the value being cleared.
    fn cleared() -> Self;
}

/// Derives [Clearable] for a type cleared to its [Default].
pub use atomecs_macros::Clearable;

/// Sets each atom's `T` to [Clearable::cleared].
///
/// The GPU backend knows that this sets every atom's `T` without looking at it, so it does not load the old value.
#[per_atom(clear)]
pub fn clear_values<T: Clearable>(value: &mut T) {
    *value = T::cleared();
}
