//! Calculation of the steady-state twolevel populations

use super::rate::TotalRateCoefficient;
use super::transition::TransitionComponent;
use crate::per_atom::{gpu_component, per_atom};
#[allow(unused_imports)]
use crate::real::{self, *, Real, Vector3};

cpu! {
    use core::marker::PhantomData;
    use bevy::prelude::*;
    use serde::{Deserialize, Serialize};
    use std::fmt;
}

/// Represents the steady-state population density of the excited state and ground state for a given atomic transition.
#[gpu_component]
#[derive(Deserialize, Serialize, Clone, Copy, Component)]
pub struct TwoLevelPopulation<T>
where
    T: TransitionComponent,
{
    /// steady-state population density of the ground state, in \[0,1\]
    pub ground: Real,
    /// steady-state population density of the excited state, in \[0,1\]
    pub excited: Real,
    marker: PhantomData<T>,
}

cpu! {
    impl<T> fmt::Display for TwoLevelPopulation<T>
    where
        T: TransitionComponent,
    {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "g:{},e:{}", self.ground, self.excited)
        }
    }
    impl<T> Default for TwoLevelPopulation<T>
    where
        T: TransitionComponent,
    {
        fn default() -> Self {
            TwoLevelPopulation {
                ground: f64::NAN,
                excited: f64::NAN,
                marker: PhantomData,
            }
        }
    }
    impl<T> TwoLevelPopulation<T>
    where
        T: TransitionComponent,
    {
        /// Calculate the ground state population from excited state population
        pub fn calculate_ground_state(&mut self) {
            self.ground = 1. - self.excited;
        }
        /// Calculate the excited state population from ground state population
        pub fn calculate_excited_state(&mut self) {
            self.excited = 1. - self.ground;
        }
    }
}

/// Calculates the TwoLevelPopulation from the natural linewidth and the [TotalRateCoefficient]
#[per_atom(filter = With<T>)]
pub fn calculate_two_level_population<T: TransitionComponent>(
    total: &TotalRateCoefficient<T>,
    twolevel: &mut TwoLevelPopulation<T>,
) {
    twolevel.excited = total.rate / (T::gamma() + 2. * total.rate);
    twolevel.ground = 1. - twolevel.excited;
}

#[cfg(test)]
pub mod tests {

    use super::*;
    use crate::{
        atom::Atom, integrator::AtomECSBatchStrategy, laser_cooling::transition::AtomicTransition,
        species::Strontium88_461,
    };
    use assert_approx_eq::assert_approx_eq;

    fn excited(total_rate: f64) -> f64 {
        let mut app = App::new();
        app.insert_resource(AtomECSBatchStrategy::default());
        let mut total = TotalRateCoefficient::<Strontium88_461>::default();
        total.rate = total_rate;
        let atom = app
            .world_mut()
            .spawn((
                Atom,
                Strontium88_461,
                total,
                TwoLevelPopulation::<Strontium88_461>::default(),
            ))
            .id();
        app.add_systems(Update, calculate_two_level_population::<Strontium88_461>);
        app.update();
        app.world()
            .get::<TwoLevelPopulation<Strontium88_461>>(atom)
            .unwrap()
            .excited
    }

    #[test]
    fn test_calculate_twolevel_population_system() {
        let rate = 2_000_000.0;
        assert_approx_eq!(
            excited(rate),
            rate / (Strontium88_461::gamma() + 2.0 * rate),
            1e-5_f64
        );
    }

    #[test]
    fn test_popn_high_intensity_limit() {
        assert_approx_eq!(excited(4.0e10), 0.5, 0.01);
    }
}
