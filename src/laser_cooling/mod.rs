//! A module that implements systems and components for calculating optical scattering forces in AtomECS.

use crate::ramp::Lerp;
use crate::schedule::{configure_simulation_sets, SimulationSet};
use crate::{constant, laser::LaserPlugin};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::marker::PhantomData;
use transition::AtomicTransition;

use self::{photons_scattered::ScatteringFluctuationsOption, transition::TransitionComponent};

pub mod doppler;
pub mod force;
pub mod photons_scattered;
pub mod rate;
pub mod repump;
pub mod sampler;
mod sampler_masks;
pub mod transition;
pub mod twolevel;
pub mod zeeman;

/// A component representing light properties used for laser cooling.
///
/// Holds information about polarization and wavelength
/// and works as a marker for all laser cooling processes.
#[derive(Deserialize, Serialize, Clone, Copy, Component)]
#[component(storage = "SparseSet")]
pub struct CoolingLight {
    /// Polarisation of the laser light, 1 for +, -1 for -,
    ///
    /// Note that the polarization is defined by the quantization vector (e.g. magnetic field)
    /// and not (always) in direction of the wavevector. Look at the given examples of 3D-MOT
    /// simulations to see a working example if unsure.
    ///
    /// Currently this is an integer value since every partial polarization can be expressed
    /// as a superposition of fully polarized beams. It  is possible that this will be
    /// changed to a non-integer value in the future.
    pub polarization: i32,

    /// wavelength of the laser light, in SI units of m.
    pub wavelength: f64,
}
impl Lerp<CoolingLight> for CoolingLight {
    fn lerp(&self, b: &CoolingLight, amount: f64) -> Self {
        CoolingLight {
            polarization: self.polarization,
            wavelength: self.wavelength - (self.wavelength - b.wavelength) * amount,
        }
    }
}
impl CoolingLight {
    /// Frequency of the cooling light in units of Hz
    pub fn frequency(&self) -> f64 {
        constant::C / self.wavelength
    }

    /// Wavenumber of the cooling light, in units of 2pi inverse metres.
    pub fn wavenumber(&self) -> f64 {
        2.0 * constant::PI / self.wavelength
    }

    /// Creates a `CoolingLight` component from the desired atomic species.
    ///
    /// # Arguments
    ///
    /// * `<T>`: The atomic transition to take the base wavelength from.
    ///
    /// * `detuning`: Detuning of the laser from transition in units of MHz
    ///
    /// * `polarization`: Polarization of the cooling beam.
    pub fn for_transition<T>(detuning: f64, polarization: i32) -> Self
    where
        T: AtomicTransition,
    {
        let freq = T::frequency() + detuning * 1.0e6;
        CoolingLight {
            wavelength: constant::C / freq,
            polarization,
        }
    }
}

/// Attaches components required for laser calculations to laser beams with a [CoolingLight] component.
pub fn attach_components_to_cooling_lasers(
    requires_query: Query<
        Entity,
        (
            With<CoolingLight>,
            Without<crate::laser::RequiresIntensityCalculation>,
        ),
    >,
    index_query: Query<Entity, (With<CoolingLight>, Without<crate::laser::index::LaserIndex>)>,
    mut commands: Commands,
) {
    for e in requires_query.iter() {
        commands
            .entity(e)
            .insert(crate::laser::RequiresIntensityCalculation);
    }
    for e in index_query.iter() {
        commands
            .entity(e)
            .insert(crate::laser::index::LaserIndex::default());
    }
}

/// Makes atoms of the species `T` carry the components used to calculate the scattering force on them.
///
/// Bevy adds required components when an atom gets `T`, unless it already has them, so an atom may be created with
/// its transition already disabled.
fn require_components_for_species<T, const N: usize>(app: &mut App)
where
    T: TransitionComponent,
{
    app.register_required_components_with::<T, doppler::DopplerShiftSamplers<N>>(|| doppler::DopplerShiftSamplers {
        contents: [doppler::DopplerShiftSampler::default(); N],
    });
    app.register_required_components_with::<T, sampler::LaserDetuningSamplers<T, N>>(|| {
        sampler::LaserDetuningSamplers {
            contents: [sampler::LaserDetuningSampler::default(); N],
        }
    });
    app.register_required_components_with::<T, rate::RateCoefficients<T, N>>(|| rate::RateCoefficients {
        contents: [rate::RateCoefficient::<T>::default(); N],
    });
    app.register_required_components::<T, transition::TransitionStatus<T>>();
    app.register_required_components::<T, twolevel::TwoLevelPopulation<T>>();
    app.register_required_components::<T, photons_scattered::TotalPhotonsScattered<T>>();
    app.register_required_components_with::<T, photons_scattered::ExpectedPhotonsScatteredVector<T, N>>(|| {
        photons_scattered::ExpectedPhotonsScatteredVector {
            contents: [photons_scattered::ExpectedPhotonsScattered::default(); N],
        }
    });
    app.register_required_components_with::<T, photons_scattered::ActualPhotonsScatteredVector<T, N>>(|| {
        photons_scattered::ActualPhotonsScatteredVector {
            contents: [photons_scattered::ActualPhotonsScattered::default(); N],
        }
    });
    app.register_required_components_with::<T, sampler_masks::CoolingLaserSamplerMasks<N>>(|| {
        sampler_masks::CoolingLaserSamplerMasks {
            contents: [sampler_masks::CoolingLaserSamplerMask::default(); N],
        }
    });
    app.register_required_components::<T, zeeman::ZeemanShiftSampler<T>>();
}

#[derive(PartialEq, Clone, Hash, Debug, Eq, SystemSet)]
pub enum LaserCoolingSystemsSet {
    Set,
    DetuningRequirements,
    TwoLevelPopulationRequirements,
}

/// Systems which run once for each cooled species.
#[derive(PartialEq, Clone, Hash, Debug, Eq, SystemSet)]
enum SpeciesSet {
    DopplerShifts,
    Masks,
    Forces,
}

/// This plugin performs simulations of laser cooling using a two-level rate equation approach.
///
/// For more information see [crate::laser_cooling].
///
/// # Generic Arguments
///
/// * `T`: The laser cooling transition to solve the two-level system for.
///
/// * `N`: The maximum number of laser beams (must match the `LaserPlugin`).
#[derive(Default)]
pub struct LaserCoolingPlugin<T, const N: usize>(PhantomData<T>)
where
    T: TransitionComponent;
impl<T, const N: usize> Plugin for LaserCoolingPlugin<T, N>
where
    T: TransitionComponent,
{
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<LaserPlugin<N>>() {
            panic!("This plugin requires a LaserPlugin<N> to be added to the app first.");
        }
        configure_simulation_sets(app);
        app.configure_sets(
            Update,
            (
                // Each species adds these systems again, and they write the same values every time.
                SpeciesSet::DopplerShifts.ambiguous_with(SpeciesSet::DopplerShifts),
                SpeciesSet::Masks.ambiguous_with(SpeciesSet::Masks),
                // An atom has only one species, so the order in which species add forces is irrelevant.
                SpeciesSet::Forces.ambiguous_with(SpeciesSet::Forces),
            ),
        );
        require_components_for_species::<T, N>(app);
        // Configure cooling lasers in `Initialise`, so they carry `RequiresIntensityCalculation` and
        // `LaserIndex` before the systems that sample laser intensity read them.
        app.add_systems(
            Update,
            attach_components_to_cooling_lasers.in_set(SimulationSet::Initialise),
        );
        app.add_systems(Update,
            (
                sampler_masks::populate_cooling_light_masks::<N>
                    .in_set(SimulationSet::SampleLasers)
                    .in_set(SpeciesSet::Masks)
                    .in_set(LaserCoolingSystemsSet::TwoLevelPopulationRequirements)
                    .after(crate::laser::LaserSystemsSet::IndexLasers),
                doppler::calculate_doppler_shift::<N>
                    .in_set(SimulationSet::SampleLasers)
                    .in_set(SpeciesSet::DopplerShifts)
                    .in_set(LaserCoolingSystemsSet::DetuningRequirements)
                    .after(crate::laser::LaserSystemsSet::IndexLasers),
                zeeman::calculate_zeeman_shift::<T>
                    .in_set(SimulationSet::SampleFields)
                    .in_set(LaserCoolingSystemsSet::DetuningRequirements)
                    .after(crate::magnetic::calculate_magnetic_field_magnitude_gradient),
                (
                    sampler::calculate_laser_detuning::<N, T>,
                    rate::calculate_rate_coefficients::<N, T>
                        .in_set(LaserCoolingSystemsSet::TwoLevelPopulationRequirements),
                    twolevel::calculate_two_level_population::<N, T>,
                    photons_scattered::calculate_mean_total_photons_scattered::<T>,
                    photons_scattered::calculate_expected_photons_scattered::<N, T>,
                    photons_scattered::calculate_actual_photons_scattered::<N, T>,
                )
                    .chain()
                    .in_set(SimulationSet::Scatter),
                (
                    force::calculate_absorption_forces::<N, T>,
                    force::calculate_emission_forces::<N, T>,
                )
                    .chain()
                    .in_set(SimulationSet::Forces)
                    .in_set(SpeciesSet::Forces)
                    .after(SimulationSet::Scatter)
                    // Add forces in a fixed order, so that rounding is reproducible.
                    .after(crate::gravity::apply_gravitational_forces)
                    .after(crate::magnetic::force::apply_magnetic_forces)
                    .after(crate::dipole::force::apply_dipole_force_system::<N>),
            )
                .in_set(LaserCoolingSystemsSet::Set),
        );

        // Note - not sure yet how this plays with multiple cooling transitions.#
        //  E.g., Populate cooling masks will run twice if two plugins are added? How to guarantee safety?
        //  Maybe it is automatically assured because they will have the same labels?
        //  How generally to ensure the parallel systems all operate in the right order?
        //  Need to make sure each <T> 'stays in its lane', e.g. only writes values for those lasers.
        //
        // Have a base non-generic plugin, which does non-generic components, and add a generic plugin for species-specific systems?
        app.world_mut().init_resource::<ScatteringFluctuationsOption>();
    }
}

#[cfg(test)]
pub mod tests {

    use crate::{atom::Atom, laser::index::LaserIndex, species::Rubidium87_780D2};

    use super::*;
    use assert_approx_eq::assert_approx_eq;

    #[test]
    fn test_add_index_component_to_cooling_lights() {
        let mut app = App::new();

        let test_entity = app
            .world_mut()
            .spawn(CoolingLight {
                polarization: 1,
                wavelength: 780e-9,
            })
            .id();

        app.add_systems(Update, attach_components_to_cooling_lasers);
        app.update();

        assert!(app.world().entity(test_entity).contains::<LaserIndex>());
    }

    /// Atoms of a cooled species carry its components as soon as they are made, and keep a transition that was
    /// disabled when they were made.
    #[test]
    fn test_species_requires_components() {
        use crate::species::Strontium88_461;
        let mut app = App::new();
        app.add_plugins(LaserPlugin::<4>);
        app.add_plugins(LaserCoolingPlugin::<Strontium88_461, 4>::default());
        let atom = app.world_mut().spawn((Atom, Strontium88_461)).id();
        let disabled = app
            .world_mut()
            .spawn((Atom, Strontium88_461, transition::TransitionStatus::<Strontium88_461>::new(false)))
            .id();
        let entity = app.world().entity(atom);
        assert!(entity.contains::<zeeman::ZeemanShiftSampler<Strontium88_461>>());
        assert!(entity.contains::<sampler::LaserDetuningSamplers<Strontium88_461, 4>>());
        assert!(entity.contains::<photons_scattered::ActualPhotonsScatteredVector<Strontium88_461, 4>>());
        assert!(entity.contains::<sampler_masks::CoolingLaserSamplerMasks<4>>());
        assert!(entity.get::<transition::TransitionStatus<Strontium88_461>>().unwrap().enabled);
        assert!(!app
            .world()
            .entity(disabled)
            .get::<transition::TransitionStatus<Strontium88_461>>()
            .unwrap()
            .enabled);
        // Other species are not given them.
        let other = app.world_mut().spawn((Atom, Rubidium87_780D2)).id();
        assert!(!app.world().entity(other).contains::<zeeman::ZeemanShiftSampler<Strontium88_461>>());
    }

    #[test]
    fn test_for_species() {
        let detuning = 12.0;
        let light = CoolingLight::for_transition::<Rubidium87_780D2>(detuning, 1);
        assert_approx_eq!(
            light.frequency(),
            Rubidium87_780D2::frequency() + 1.0e6 * detuning
        );
    }
}
