//! A module that implements systems and components for calculating optical scattering forces in AtomECS.

use crate::clear::clear_values;
use crate::initiate::NewlyCreated;
use crate::laser::{index::LaserIndex, LaserPlugin};
use crate::per_atom::{others_changed, reset_linked};
use crate::schedule::{configure_simulation_sets, SimulationSet};
pub use atomecs_kernels::laser_cooling::*;
use bevy::prelude::*;
use std::marker::PhantomData;

use doppler::{DopplerShiftSampler, DopplerShiftSamplers};
use force::EmissionForceOption;
use photons_scattered::{
    ActualPhotonsScattered, ActualPhotonsScatteredVector, ExpectedPhotonsScattered,
    ExpectedPhotonsScatteredVector, ScatteringFluctuationsOption, TotalActualPhotonsScattered,
    TotalPhotonsScattered,
};
use rate::{RateCoefficient, RateCoefficients, TotalRateCoefficient};
use sampler::{LaserDetuningSampler, LaserDetuningSamplers};
use transition::{TransitionComponent, TransitionStatus};
use twolevel::TwoLevelPopulation;
use zeeman::ZeemanShiftSampler;

pub mod repump;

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

/// A system which attaches components required for optical scattering force calculation to newly created atoms.
///
/// They are recognized as newly created if they are associated with
/// the `NewlyCreated` component.
pub fn attach_components_to_newly_created_atoms<const N: usize, T>(
    query: Query<Entity, (With<NewlyCreated>, With<T>)>,
    mut commands: Commands,
) where
    T: TransitionComponent,
{
    for entity in query.iter() {
        commands
            .entity(entity)
            .insert((
                DopplerShiftSamplers::<N>::default(),
                ZeemanShiftSampler::<T>::default(),
                LaserDetuningSamplers::<T, N>::default(),
                RateCoefficients::<T, N>::default(),
                TotalRateCoefficient::<T>::default(),
                TwoLevelPopulation::<T>::default(),
                TotalPhotonsScattered::<T>::default(),
                ExpectedPhotonsScatteredVector::<T, N>::default(),
                ActualPhotonsScatteredVector::<T, N>::default(),
                TotalActualPhotonsScattered::<T>::default(),
            ))
            // Atoms may be created with the transition already disabled.
            .insert_if_new(TransitionStatus::<T>::default());
    }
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
                // An atom has only one species, so the order in which species add forces is irrelevant.
                SpeciesSet::Forces.ambiguous_with(SpeciesSet::Forces),
            ),
        );
        app.add_systems(
            Update,
            attach_components_to_newly_created_atoms::<N, T>
                .in_set(crate::initiate::InitiateSet::AttachToNewlyCreated)
                // Lets the GPU backend skip a sync when there is nothing to do.
                .run_if(any_with_component::<crate::initiate::NewlyCreated>),
        );
        // Configure cooling lasers in `Initialise`, so they carry `RequiresIntensityCalculation` and
        // `LaserIndex` before the systems that sample laser intensity read them.
        app.add_systems(
            Update,
            attach_components_to_cooling_lasers.in_set(SimulationSet::Initialise),
        );
        app.add_systems(
            Update,
            (
                (
                    reset_linked::<DopplerShiftSampler, N>
                        .run_if(others_changed::<LaserIndex, CoolingLight>),
                    doppler::calculate_doppler_shift::<N>,
                )
                    .chain()
                    .in_set(SimulationSet::SampleLasers)
                    .in_set(SpeciesSet::DopplerShifts)
                    .in_set(LaserCoolingSystemsSet::DetuningRequirements)
                    .after(crate::laser::LaserSystemsSet::IndexLasers),
                (
                    clear_values::<zeeman::ZeemanShiftSampler<T>>,
                    zeeman::calculate_zeeman_shift::<T>,
                )
                    .chain()
                    .in_set(SimulationSet::SampleFields)
                    .in_set(LaserCoolingSystemsSet::DetuningRequirements)
                    .after(crate::magnetic::calculate_magnetic_field_magnitude_gradient),
                (
                    (
                        reset_linked::<LaserDetuningSampler<T>, N>,
                        reset_linked::<RateCoefficient<T>, N>,
                        reset_linked::<ExpectedPhotonsScattered<T>, N>,
                        reset_linked::<ActualPhotonsScattered<T>, N>,
                    )
                        .run_if(others_changed::<LaserIndex, CoolingLight>),
                    sampler::calculate_laser_detunings::<T>,
                    sampler::calculate_laser_detuning::<N, T>,
                    rate::calculate_rate_coefficients::<N, T>
                        .in_set(LaserCoolingSystemsSet::TwoLevelPopulationRequirements),
                    clear_values::<rate::TotalRateCoefficient<T>>,
                    rate::add_to_total_rate::<N, T>,
                    clear_values::<twolevel::TwoLevelPopulation<T>>,
                    twolevel::calculate_two_level_population::<T>,
                    clear_values::<photons_scattered::TotalPhotonsScattered<T>>,
                    photons_scattered::calculate_mean_total_photons_scattered::<T>,
                    photons_scattered::calculate_expected_photons_scattered::<N, T>,
                    photons_scattered::calculate_actual_photons_scattered::<N, T>,
                    clear_values::<photons_scattered::TotalActualPhotonsScattered<T>>,
                    photons_scattered::add_to_total_actual_photons::<N, T>,
                )
                    .chain()
                    .in_set(SimulationSet::Scatter),
                (
                    force::calculate_absorption_forces::<N, T>,
                    force::calculate_emission_forces::<T>
                        .run_if(resource_exists::<EmissionForceOption>),
                )
                    .chain()
                    .in_set(SimulationSet::Forces)
                    .in_set(SpeciesSet::Forces)
                    .after(SimulationSet::Scatter)
                    // Add forces in a fixed order, so that rounding is reproducible.
                    .after(crate::gravity::apply_gravitational_forces)
                    .after(crate::magnetic::force::apply_magnetic_forces)
                    .after(crate::dipole::force::apply_dipole_force_system::<N>),
                repump::make_atoms_dark::<T>
                    .run_if(resource_exists::<repump::RepumpLoss>)
                    .after(SimulationSet::Scatter)
                    // `Dark` must be inserted before atoms are despawned. Nothing else in this step
                    // needs it, so avoid a sync point.
                    .before_ignore_deferred(SimulationSet::Cleanup),
            )
                .in_set(LaserCoolingSystemsSet::Set),
        );

        app.world_mut()
            .init_resource::<ScatteringFluctuationsOption>();
        // Each cooling laser has a detuning from each transition.
        app.register_required_components::<CoolingLight, sampler::LaserDetuning<T>>();
    }
}

#[cfg(test)]
pub mod tests {

    use crate::{laser_cooling::transition::AtomicTransition, species::Rubidium87_780D2};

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
