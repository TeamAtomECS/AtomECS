//! Creation of atoms in a controlled manner and realease into the simulation

pub mod emit;
pub mod gaussian;
pub mod mass;
pub mod oven;
pub mod precalc;
pub mod surface;
pub mod species;

use bevy::prelude::*;

use rand;
use rand::distr::Distribution;
use rand::distr::weighted::WeightedIndex;
use rand::Rng;
use std::marker::PhantomData;

use self::species::AtomCreator;
use crate::schedule::{configure_simulation_sets, SimulationSet};

#[derive(Resource)]
pub struct VelocityCap {
    /// The maximum speed of an atom emitted by an atom source. See [Velocity](struct.Velocity.html) for units.
    pub value: f64,
}

impl Default for VelocityCap {
    fn default() -> Self {
        VelocityCap { value: std::f64::MAX } // Default to no cap on velocity
    }
}

/// This plugin implements the creation of atoms of a given species from sources such as ovens or vacuum chambers.
/// 
/// See also [crate::atom_sources].
/// 
/// # Generic Arguments
/// 
/// * `T`: The atom species to create, which must implement the `AtomCreator` trait.
#[derive(Default)]
pub struct AtomSourcePlugin<T>(PhantomData<T>) where T : AtomCreator;

impl<T> Plugin for AtomSourcePlugin<T> where T : AtomCreator + 'static {
    fn build(&self, app: &mut App) {
        configure_simulation_sets(app);
        // The create systems need the results of these, so add them before the sync point of `Initialise`.
        app.add_systems(
            Update,
            (
                precalc::precalculate_for_species_system::<oven::Oven<T>>,
                precalc::precalculate_for_species_system::<surface::SurfaceSource<T>>,
                gaussian::precalculate_for_gaussian_source_system::<T>,
            )
                .chain_ignore_deferred()
                .in_set(SimulationSet::Initialise),
        );
        // None of these need to see new atoms or other changes made by commands, so avoid sync points.
        app.add_systems(
            Update,
            (
                emit::emit_number_per_frame_system,
                emit::emit_fixed_rate_system
                    .after_ignore_deferred(emit::emit_number_per_frame_system),
                oven::oven_create_atoms_system::<T>
                    .after_ignore_deferred(emit::emit_fixed_rate_system),
                surface::create_atoms_on_surface_system::<T>
                    .after_ignore_deferred(emit::emit_fixed_rate_system),
                gaussian::gaussian_create_atoms_system::<T>
                    .after_ignore_deferred(emit::emit_fixed_rate_system),
                emit::emit_once_system
                    .after_ignore_deferred(oven::oven_create_atoms_system::<T>)
                    .after_ignore_deferred(surface::create_atoms_on_surface_system::<T>)
                    .after_ignore_deferred(gaussian::gaussian_create_atoms_system::<T>)
            )
                .in_set(SimulationSet::Create),
        );
    }
}


/// A simple probability distribution which uses weighted indices to retrieve values.
pub struct WeightedProbabilityDistribution {
    values: Vec<f64>,
    weighted_index: WeightedIndex<f64>,
}

impl WeightedProbabilityDistribution {
    pub fn new(values: Vec<f64>, weights: Vec<f64>) -> Self {
        WeightedProbabilityDistribution {
            values,
            weighted_index: WeightedIndex::new(&weights).unwrap(),
        }
    }
}

impl Distribution<f64> for WeightedProbabilityDistribution {
    fn sample<R: Rng + ?Sized>(&self, rng: &mut R) -> f64 {
        let index = self.weighted_index.sample(rng);
        self.values[index]
    }
}
