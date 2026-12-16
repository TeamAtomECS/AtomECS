//! The kernels of a transition. See [transition_kernels](crate::transition_kernels).

/// Makes the GPU kernels of every function of transition `$t`, in a module `$name`. Needed once for each transition, in
/// a crate of kernels: AtomECS has them for the transitions it comes with, and a transition of your own needs them in
/// your crate of kernels. `$t` is the name of the transition, which must be in scope.
///
/// ```ignore
/// atomecs::transition_kernels!(caesium, Caesium133_852D2);
/// ```
#[macro_export]
macro_rules! transition_kernels {
    ($name:ident, $t:ident) => {
        pub mod $name {
            use super::$t;
            use atomecs::atom::*;
            use atomecs::clear::*;
            use atomecs::integrator::*;
            use atomecs::laser::gaussian::*;
            use atomecs::laser::intensity::*;
            use atomecs::laser_cooling::doppler::*;
            use atomecs::laser_cooling::force::*;
            use atomecs::laser_cooling::photons_scattered::*;
            use atomecs::laser_cooling::rate::*;
            use atomecs::laser_cooling::repump::*;
            use atomecs::laser_cooling::sampler::*;
            use atomecs::laser_cooling::transition::*;
            use atomecs::laser_cooling::twolevel::*;
            use atomecs::laser_cooling::zeeman::*;
            use atomecs::laser_cooling::*;
            use atomecs::magnetic::*;
            use atomecs::per_atom::Random;

            atomecs::calculate_zeeman_shift_kernel!($t);
            atomecs::calculate_laser_detuning_kernel!($t);
            atomecs::calculate_rate_coefficients_kernel!($t);
            atomecs::add_to_total_rate_kernel!($t);
            atomecs::calculate_two_level_population_kernel!($t);
            atomecs::calculate_mean_total_photons_scattered_kernel!($t);
            atomecs::calculate_expected_photons_scattered_kernel!($t);
            atomecs::calculate_actual_photons_scattered_kernel!($t);
            atomecs::add_to_total_actual_photons_kernel!($t);
            atomecs::calculate_absorption_forces_kernel!($t);
            atomecs::calculate_emission_forces_kernel!($t);
            atomecs::make_atoms_dark_kernel!($t);

            // Each use of a macro needs a module of its own.
            pub mod clear_zeeman {
                use super::*;
                atomecs::clear_values_kernel!(ZeemanShiftSampler<$t>);
            }
            pub mod clear_total_rate {
                use super::*;
                atomecs::clear_values_kernel!(TotalRateCoefficient<$t>);
            }
            pub mod clear_two_level {
                use super::*;
                atomecs::clear_values_kernel!(TwoLevelPopulation<$t>);
            }
            pub mod clear_total_photons {
                use super::*;
                atomecs::clear_values_kernel!(TotalPhotonsScattered<$t>);
            }
            pub mod clear_total_actual_photons {
                use super::*;
                atomecs::clear_values_kernel!(TotalActualPhotonsScattered<$t>);
            }
        }
    };
}
