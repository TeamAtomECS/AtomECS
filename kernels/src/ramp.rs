//! Interpolation between two values of a component.

/// Derives [Lerp] for a struct, interpolating each field. The struct must be `Clone`.
pub use atomecs_macros::Lerp;

pub trait Lerp<T> {
    /// Linearly interpolates from self to b by the given amount (in range 0 to 1).
    fn lerp(&self, b: &T, amount: f64) -> Self;
}
