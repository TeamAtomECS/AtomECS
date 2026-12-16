//! The GPU kernels of AtomECS: one for each `#[per_atom]` function, and each transition it is used with.
//!
//! Build twice in this directory, as `atomecs` ships both:
//!
//! - `cargo gpu build`, giving `src/gpu/atomecs.spv`, for any GPU;
//! - `cargo gpu build --features int64 --capabilities Int64`, giving `src/gpu/atomecs_int64.spv`, for GPUs with 64-bit
//!   integers, on which random numbers are faster.
//!
//! Kernels which a user's own functions or transitions need are made in the same way, in a crate of their own.
#![cfg(target_arch = "spirv")]
#![no_std]

/// Kernels that do not depend on the transition.
pub mod common {
    use atomecs::atom::*;
    use atomecs::clear::*;
    use atomecs::destructor::*;
    use atomecs::dipole::force::*;
    use atomecs::dipole::*;
    use atomecs::gravity::*;
    use atomecs::integrator::*;
    use atomecs::laser::frame::*;
    use atomecs::laser::gaussian::*;
    use atomecs::laser::intensity::*;
    use atomecs::laser::intensity_gradient::*;
    use atomecs::laser_cooling::doppler::*;
    use atomecs::laser_cooling::*;
    use atomecs::magnetic::analytic::*;
    use atomecs::magnetic::force::*;
    use atomecs::magnetic::quadrupole::*;
    use atomecs::magnetic::uniform::*;
    use atomecs::magnetic::*;
    use atomecs::shapes::*;
    use atomecs::sim_region::*;

    atomecs::velocity_verlet_integrate_position_kernel!();
    atomecs::velocity_verlet_integrate_velocity_kernel!();
    atomecs::apply_gravitational_forces_kernel!();
    atomecs::calculate_magnetic_field_magnitude_kernel!();
    atomecs::calculate_magnetic_field_magnitude_gradient_kernel!();
    atomecs::apply_magnetic_forces_kernel!();
    atomecs::apply_dipole_force_system_kernel!();
    atomecs::calculate_doppler_shift_kernel!();
    // Their type parameter only chooses lasers, which the CPU does.
    atomecs::sample_laser_intensities_kernel!();
    atomecs::sample_gaussian_laser_intensity_gradient_kernel!();
    // Built-in fields know their gradient, so need no step. Each use of a macro needs a module of its own.
    pub mod quadrupole_3d {
        use super::*;
        atomecs::calculate_field_contributions_kernel!(QuadrupoleField3D, 0);
    }
    pub mod quadrupole_2d {
        use super::*;
        atomecs::calculate_field_contributions_kernel!(QuadrupoleField2D, 0);
    }
    pub mod uniform {
        use super::*;
        atomecs::calculate_field_contributions_kernel!(UniformMagneticField, 0);
    }
    pub mod clear_force {
        use super::*;
        atomecs::clear_values_kernel!(Force);
    }
    pub mod clear_magnetic_field_sampler {
        use super::*;
        atomecs::clear_values_kernel!(MagneticFieldSampler);
    }
    atomecs::request_removal_outside_region_kernel!();
    pub mod clear_region_test {
        use super::*;
        atomecs::clear_values_kernel!(RegionTest);
    }
    pub mod region_sphere {
        use super::*;
        atomecs::perform_region_tests_kernel!(Sphere);
    }
    pub mod region_cuboid {
        use super::*;
        atomecs::perform_region_tests_kernel!(Cuboid);
    }
    pub mod region_cylinder {
        use super::*;
        atomecs::perform_region_tests_kernel!(Cylinder);
    }
}

/// Makes the kernels of one transition.
macro_rules! transition {
    ($name:ident, $t:ident) => {
        pub mod $name {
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
            use atomecs::species::*;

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
transition!(strontium88_461, Strontium88_461);
transition!(rubidium87_780d2, Rubidium87_780D2);
transition!(strontium88_689, Strontium88_689);
