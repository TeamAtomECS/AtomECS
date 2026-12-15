//! Calculation of scattering events of photons with atoms

use super::transition::TransitionComponent;
use crate::integrator::Timestep;
use crate::laser_cooling::rate::{RateCoefficient, TotalRateCoefficient};
use crate::laser_cooling::twolevel::TwoLevelPopulation;
use crate::per_atom::{gpu_component, per_atom, Random};
#[allow(unused_imports)]
use crate::real::{self, *, Real, Vector3};

cpu! {
    use super::CoolingLight;
    use core::marker::PhantomData;
    use crate::gpu_data::{GpuData, Leaf};
    use crate::laser::index::LaserIndex;
    use crate::per_atom::{Linked, PerOther};
    use bevy::prelude::*;
    use serde::{Deserialize, Serialize};
    use std::fmt;
}

/// Holds the total number of photons that the atom is expected to scatter
/// in the current simulation step from all beams.
///
/// This is an early estimation used to determine the more precise `ExpectedPhotonsScattered`
/// afterwards.
#[gpu_component]
#[derive(Clone, Copy, Serialize, Component)]
pub struct TotalPhotonsScattered<T>
where
    T: TransitionComponent,
{
    /// Number of photons scattered from all beams
    pub total: Real,
    phantom: PhantomData<T>,
}

cpu! {
    impl<T> Default for TotalPhotonsScattered<T>
    where
        T: TransitionComponent,
    {
        fn default() -> Self {
            TotalPhotonsScattered {
                total: f64::NAN,
                phantom: PhantomData,
            }
        }
    }
}

/// Calcutates the total number of photons scattered in one iteration step
///
/// This can be calculated by: Timestep * TwolevelPopulation * Linewidth
#[per_atom(filter = With<T>)]
pub fn calculate_mean_total_photons_scattered<T: TransitionComponent>(
    timestep: Res<Timestep>,
    twolevel: &TwoLevelPopulation<T>,
    total: &mut TotalPhotonsScattered<T>,
) {
    total.total = timestep.delta * T::gamma() * twolevel.excited;
}

/// The number of photons scattered by the atom from a single, specific beam
#[gpu_component]
#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct ExpectedPhotonsScattered<T>
where
    T: TransitionComponent,
{
    ///photons scattered by the atom from a specific beam
    scattered: Real,
    phantom: PhantomData<T>,
}

cpu! {
    impl<T> Default for ExpectedPhotonsScattered<T>
    where
        T: TransitionComponent,
    {
        fn default() -> Self {
            ExpectedPhotonsScattered {
                scattered: 0.0,
                phantom: PhantomData,
            }
        }
    }

    impl<T: TransitionComponent> PerOther for ExpectedPhotonsScattered<T> {
        type Index = LaserIndex;
    }
    impl<T: TransitionComponent> fmt::Display for ExpectedPhotonsScattered<T> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.scattered.fmt(f)
        }
    }

    /// Component that holds an [ExpectedPhotonsScattered] for each laser.
    pub type ExpectedPhotonsScatteredVector<T, const N: usize> = Linked<ExpectedPhotonsScattered<T>, N>;
}

/// Calculates the expected mean number of Photons scattered by each laser in one iteration step
///
/// It is required that the `TotalPhotonsScattered` is already updated since this System divides
/// them between the CoolingLight entities.
#[per_atom(other_filter = With<CoolingLight>)]
pub fn calculate_expected_photons_scattered<T: TransitionComponent>(
    #[linked] rate: &RateCoefficient<T>,
    total_rate: &TotalRateCoefficient<T>,
    total: &TotalPhotonsScattered<T>,
    #[linked] expected: &mut ExpectedPhotonsScattered<T>,
) {
    // There are no photons to share out if no laser excites the atom.
    expected.scattered = if total_rate.rate > 0.0 {
        rate.rate / total_rate.rate * total.total
    } else {
        0.0
    };
}

/// The number of photons actually scattered by the atom from a single, specific beam
///
/// If `EnableScatteringFluctuations` is not activated, this will be the same as
/// `ExpectedPhotonsScattered`.
///
/// If `EnableScatteringFluctuations` is activated, this number represents the outcome
/// of a sampling process from a poisson distribution where the lambda parameter is
/// `ExpectedPhotonsScattered`. This adds an additional degree of randomness to
/// the simulation that helps to recreate the recoil limit.  
#[gpu_component]
#[derive(Deserialize, Serialize, Clone, Copy)]
pub struct ActualPhotonsScattered<T>
where
    T: TransitionComponent,
{
    ///  number of photons actually scattered by an atomic transition from a specific beam.
    pub scattered: Real,
    phantom: PhantomData<T>,
}

cpu! {
    impl<T> Default for ActualPhotonsScattered<T>
    where
        T: TransitionComponent,
    {
        fn default() -> Self {
            ActualPhotonsScattered {
                scattered: 0.0,
                phantom: PhantomData,
            }
        }
    }

    impl<T: TransitionComponent> PerOther for ActualPhotonsScattered<T> {
        type Index = LaserIndex;
    }
    impl<T: TransitionComponent> fmt::Display for ActualPhotonsScattered<T> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.scattered.fmt(f)
        }
    }

    /// Component that holds an [ActualPhotonsScattered] for each laser.
    pub type ActualPhotonsScatteredVector<T, const N: usize> = Linked<ActualPhotonsScattered<T>, N>;
    impl<T, const N: usize> Linked<ActualPhotonsScattered<T>, N>
    where
        T: TransitionComponent,
    {
        /// Calculate the sum of all entries
        pub fn calculate_total_scattered(&self) -> u64 {
            let mut sum: f64 = 0.0;
            for item in &self.contents {
                sum += item.scattered;
            }
            sum as u64
        }
    }
}

/// If this is added as a resource, the number of actual photons will be drawn from a poisson distribution.
///
/// Otherwise, the entries of `ActualPhotonsScatteredVector` will be identical with those of
/// `ExpectedPhotonsScatteredVector`.
#[cfg_attr(not(target_arch = "spirv"), derive(Resource, Default))]
#[derive(Clone, Copy)]
pub enum ScatteringFluctuationsOption {
    Off,
    #[cfg_attr(not(target_arch = "spirv"), default)]
    On,
}

cpu! {
    impl GpuData for ScatteringFluctuationsOption {
        fn size() -> usize {
            4
        }
        fn put(&self, out: &mut Vec<u8>) {
            (matches!(self, Self::On) as u32).put(1.0, None, out)
        }
        fn get(from: &mut &[u8]) -> Self {
            match u32::get(from, 1.0, None) {
                0 => Self::Off,
                _ => Self::On,
            }
        }
    }
}
#[cfg(target_arch = "spirv")]
impl Stored for ScatteringFluctuationsOption {
    type As = u32;
    #[inline]
    fn unpack(on: &u32) -> Self {
        match on {
            0 => Self::Off,
            _ => Self::On,
        }
    }
}

/// Calcutates the actual number of photons scattered by each CoolingLight entity in one iteration step
/// by drawing from a Poisson Distribution that has `ExpectedPhotonsScattered` as the lambda parameter.
#[per_atom(other_filter = With<CoolingLight>)]
pub fn calculate_actual_photons_scattered<T: TransitionComponent>(
    random: &mut Random,
    fluctuations: Res<ScatteringFluctuationsOption>,
    #[linked] expected: &ExpectedPhotonsScattered<T>,
    #[linked] actual: &mut ActualPhotonsScattered<T>,
) {
    actual.scattered = match fluctuations {
        ScatteringFluctuationsOption::Off => expected.scattered,
        // Skip the random number when even one photon is unlikely.
        ScatteringFluctuationsOption::On if expected.scattered <= 1.0e-5 => 0.0,
        ScatteringFluctuationsOption::On => random.poisson(expected.scattered),
    };
}

/// The number of photons actually scattered by the atom from all beams. The sum of [ActualPhotonsScattered].
#[gpu_component]
#[derive(Clone, Copy, Default, Serialize, Component)]
pub struct TotalActualPhotonsScattered<T>
where
    T: TransitionComponent,
{
    pub total: Real,
    phantom: PhantomData<T>,
}

/// Sets the total to zero, before [add_to_total_actual_photons] adds each laser.
#[per_atom]
pub fn clear_total_actual_photons<T: TransitionComponent>(
    total: &mut TotalActualPhotonsScattered<T>,
) {
    total.total = 0.0;
}

/// Adds the photons of each cooling laser to [TotalActualPhotonsScattered].
#[per_atom(other_filter = With<CoolingLight>)]
pub fn add_to_total_actual_photons<T: TransitionComponent>(
    #[linked] actual: &ActualPhotonsScattered<T>,
    total: &mut TotalActualPhotonsScattered<T>,
) {
    total.total += actual.scattered;
}

#[cfg(test)]
pub mod tests {

    use super::*;
    use crate::{
        atom::Atom,
        integrator::AtomECSBatchStrategy,
        laser_cooling::{rate::RateCoefficients, transition::AtomicTransition},
        species::Strontium88_461,
    };
    use assert_approx_eq::assert_approx_eq;

    const LASER_COUNT: usize = 4;

    /// Tests the correct implementation of the `CalculateMeanTotalPhotonsScatteredSystem`
    #[test]
    fn test_calculate_mean_total_photons_scattered_system() {
        let mut app = App::new();
        let time_delta = 1.0e-6;
        app.insert_resource(AtomECSBatchStrategy::default());
        app.insert_resource(Timestep { delta: time_delta });

        let mut tlp = TwoLevelPopulation::<Strontium88_461>::default();
        tlp.ground = 0.7;
        tlp.excited = 0.3;

        let atom1 = app
            .world_mut()
            .spawn(TotalPhotonsScattered::<Strontium88_461>::default())
            .insert(Strontium88_461)
            .insert(Atom)
            .insert(tlp)
            .id();

        app.add_systems(Update, calculate_mean_total_photons_scattered::<Strontium88_461>);
        app.update();

        let scattered = Strontium88_461::gamma() * 0.3 * time_delta;

        assert_approx_eq!(
            app.world()
                .entity(atom1)
                .get::<TotalPhotonsScattered<Strontium88_461>>()
                .expect("entity not found")
                .total,
            scattered,
            1e-5_f64
        );
    }

    /// Tests the correct implementation of the `CalculateExpectedPhotonsScatteredSystem`
    #[test]
    fn test_calculate_expected_photons_scattered_system() {
        let mut app = App::new();
        app.insert_resource(AtomECSBatchStrategy::default());
        //We assume 16 beams with equal `RateCoefficient`s for this test
        let mut rc = RateCoefficient::<Strontium88_461>::default();
        rc.rate = 1_000_000.0;
        let mut total_rate = TotalRateCoefficient::<Strontium88_461>::default();
        total_rate.rate = LASER_COUNT as f64 * rc.rate;
        for index in 0..LASER_COUNT {
            app.world_mut().spawn((
                CoolingLight {
                    polarization: 1,
                    wavelength: 461e-9,
                },
                LaserIndex {
                    index,
                    initiated: true,
                },
            ));
        }
        let mut tps = TotalPhotonsScattered::<Strontium88_461>::default();
        tps.total = 8.0;

        let atom1 = app
            .world_mut()
            .spawn(tps)
            .insert(Atom)
            .insert(total_rate)
            .insert(RateCoefficients {
                contents: [rc; LASER_COUNT],
            })
            .insert(ExpectedPhotonsScatteredVector {
                contents: [ExpectedPhotonsScattered::<Strontium88_461>::default(); LASER_COUNT],
            })
            .id();

        app.add_systems(Update, calculate_expected_photons_scattered::<LASER_COUNT, Strontium88_461>);
        app.update();

        let scattered = 8.0 / LASER_COUNT as f64;

        assert_approx_eq!(
            app.world()
                .entity(atom1)
                .get::<ExpectedPhotonsScatteredVector<Strontium88_461, LASER_COUNT>>()
                .expect("entity not found")
                .contents[1] //all entries are equal
                .scattered,
            scattered,
            1e-5_f64
        );
    }
}
