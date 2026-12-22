//! A module that implements systems and components for calculating optical scattering forces in AtomECS.

use crate::clear::clear_values;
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

/// Makes atoms of the species `T` carry the components used to calculate the scattering force on them.
///
/// Bevy adds required components when an atom gets `T`, unless it already has them, so an atom may be created with
/// its transition already disabled.
fn require_components_for_species<T, const N: usize>(app: &mut App)
where
    T: TransitionComponent,
{
    app.register_required_components::<T, DopplerShiftSamplers<N>>();
    app.register_required_components::<T, ZeemanShiftSampler<T>>();
    app.register_required_components::<T, LaserDetuningSamplers<T, N>>();
    app.register_required_components::<T, RateCoefficients<T, N>>();
    app.register_required_components::<T, TotalRateCoefficient<T>>();
    app.register_required_components::<T, TwoLevelPopulation<T>>();
    app.register_required_components::<T, TotalPhotonsScattered<T>>();
    app.register_required_components::<T, ExpectedPhotonsScatteredVector<T, N>>();
    app.register_required_components::<T, ActualPhotonsScatteredVector<T, N>>();
    app.register_required_components::<T, TotalActualPhotonsScattered<T>>();
    app.register_required_components::<T, TransitionStatus<T>>();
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
        require_components_for_species::<T, N>(app);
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

    use crate::{atom::Atom, laser_cooling::transition::AtomicTransition, species::Rubidium87_780D2};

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
            .spawn((Atom, Strontium88_461, TransitionStatus::<Strontium88_461>::new(false)))
            .id();
        let entity = app.world().entity(atom);
        assert!(entity.contains::<ZeemanShiftSampler<Strontium88_461>>());
        assert!(entity.contains::<LaserDetuningSamplers<Strontium88_461, 4>>());
        assert!(entity.contains::<ActualPhotonsScatteredVector<Strontium88_461, 4>>());
        assert!(entity.contains::<TotalActualPhotonsScattered<Strontium88_461>>());
        assert!(entity.get::<TransitionStatus<Strontium88_461>>().unwrap().enabled);
        assert!(!app
            .world()
            .entity(disabled)
            .get::<TransitionStatus<Strontium88_461>>()
            .unwrap()
            .enabled);
        // Other species are not given them.
        let other = app.world_mut().spawn((Atom, Rubidium87_780D2)).id();
        assert!(!app.world().entity(other).contains::<ZeemanShiftSampler<Strontium88_461>>());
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
