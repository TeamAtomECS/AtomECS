use crate::per_atom::gpu_component;
use crate::real::Real;

cpu! {
    use core::marker::PhantomData;
    use bevy::prelude::*;
}

/// Physical constants of an atomic transition used for laser cooling.
///
/// Values are in the units that physics works in: SI on the CPU, and those of GPU kernels on the GPU (see
/// [crate::real]). The [transition](crate::transition) macro works them out when compiling.
pub trait AtomicTransition {
    /// The dependence of the sigma_+ transition on magnetic fields.
    /// The sigma_+ transition is shifted by `mup * field.magnitude / h` Hz.
    /// The units of mup are of Energy per magnetic field, ie Joules/Tesla.
    fn mup() -> Real;
    /// The dependence of the sigma_- transition on magnetic fields.
    /// The sigma_- transition is shifted by `mum * field.magnitude / h` Hz.
    /// The units of mup are of Energy per magnetic field, ie Joules/Tesla.
    fn mum() -> Real;
    /// The dependence of the sigma_pi transition on magnetic fields.
    /// The sigma_pi transition is shifted by `muz * field.magnitude / h` Hz.
    /// The units of mup are of Energy per magnetic field, ie Joules/Tesla.
    fn muz() -> Real;
    /// Frequency of the laser cooling transition, Hz.
    ///
    /// On the GPU, `f32` cannot resolve the difference between this and a laser's frequency. Detunings are therefore
    /// worked out on the CPU; see [LaserDetuning](super::sampler::LaserDetuning).
    fn frequency() -> Real;
    /// Linewidth of the laser cooling transition, Hz
    fn linewidth() -> Real;
    /// Saturation intensity, in units of W/m^2.
    fn saturation_intensity() -> Real;
    /// Precalculated prefactor used in the determination of rate coefficients.
    fn rate_prefactor() -> Real;
    /// The factor Gamma, equal to 2 pi times the linewidth.
    fn gamma() -> Real;
    /// Wavelength of the laser cooling transition, m.
    fn wavelength() -> Real;
}

cpu! {
    /// A transition which can be used as a component.
    pub trait TransitionComponent: AtomicTransition + Component + Send + Sync + Default + Copy {}
    impl<T: AtomicTransition + Component + Send + Sync + Default + Copy> TransitionComponent for T {}
}
/// A transition which can be used as a component.
#[cfg(target_arch = "spirv")]
pub trait TransitionComponent: AtomicTransition + Default + Copy {}
#[cfg(target_arch = "spirv")]
impl<T: AtomicTransition + Default + Copy> TransitionComponent for T {}

/// Whether an atom can currently scatter light using transition `T`.
///
/// It is added to new atoms which have the transition, and is enabled by default. An atom scatters no photons
/// on a disabled transition, and so feels no force from it.
///
/// To record *why* a transition is disabled, add a marker component such as `atomecs::laser_cooling::repump::Dark`.
#[gpu_component]
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransitionStatus<T>
where
    T: TransitionComponent,
{
    pub enabled: bool,
    phantom: PhantomData<T>,
}

cpu! {
    impl<T> TransitionStatus<T>
    where
        T: TransitionComponent,
    {
        pub fn new(enabled: bool) -> Self {
            TransitionStatus {
                enabled,
                phantom: PhantomData,
            }
        }
    }

    impl<T> Default for TransitionStatus<T>
    where
        T: TransitionComponent,
    {
        fn default() -> Self {
            Self::new(true)
        }
    }
}

/// Generates a laser-cooling transition.
///
/// # Arguments:
/// * `transition_name`: name of the generated struct.
/// * `frequency`: frequency of the laser cooling transition, in Hz.
/// * `linewidth`: linewidth of the laser cooling transition, in Hz.
/// * `saturation_intensity`: Saturation intensity, in units of W/m^2.
/// * `mup`: shift of the sigma+ transition in magnetic field, in J/T.
/// * `mum`: shift of the sigma- transition in magnetic field, in J/T.
/// * `muz`: shift of the pi transition in magnetic field, in J/T.
///
/// All are in SI units, as `f64`, e.g. [BOHRMAG](crate::constant::BOHRMAG).
#[macro_export]
macro_rules! transition {
    (
        $transition_name:ident,
        $frequency: literal,
        $linewidth: literal,
        $saturation_intensity: literal,
        $mup: expr,
        $mum: expr,
        $muz: expr
    ) => {
        /// A laser cooling transition.
        #[derive(Copy, Clone, Default)]
        #[cfg_attr(not(target_arch = "spirv"), derive(bevy::ecs::component::Component))]
        pub struct $transition_name;
        impl $crate::laser_cooling::transition::AtomicTransition for $transition_name {
            /// Frequency of the laser cooling transition, Hz.
            fn frequency() -> $crate::real::Real {
                $crate::transition!(@ $frequency / SECOND)
            }
            /// Linewidth of the laser cooling transition, Hz.
            fn linewidth() -> $crate::real::Real {
                $crate::transition!(@ $linewidth / SECOND)
            }
            /// Wavelength of the laser cooling transition, m.
            fn wavelength() -> $crate::real::Real {
                $crate::transition!(@ $crate::constant::C / $frequency * METRE)
            }
            /// The dependence of the sigma_+ transition on magnetic fields.
            /// The sigma_+ transition is shifted by `mup * field.magnitude / h` Hz.
            /// The units of mup are of Energy per magnetic field, ie Joules/Tesla.
            fn mup() -> $crate::real::Real {
                $crate::transition!(@ $mup * JOULE / TESLA)
            }
            /// The dependence of the sigma_- transition on magnetic fields.
            /// The sigma_- transition is shifted by `mum * field.magnitude / h` Hz.
            /// The units of mup are of Energy per magnetic field, ie Joules/Tesla.
            fn mum() -> $crate::real::Real {
                $crate::transition!(@ $mum * JOULE / TESLA)
            }
            /// The dependence of the sigma_pi transition on magnetic fields.
            /// The sigma_pi transition is shifted by `muz * field.magnitude / h` Hz.
            /// The units of mup are of Energy per magnetic field, ie Joules/Tesla.
            fn muz() -> $crate::real::Real {
                $crate::transition!(@ $muz * JOULE / TESLA)
            }
            /// Saturation intensity, in units of W/m^2.
            fn saturation_intensity() -> $crate::real::Real {
                $crate::transition!(@ $saturation_intensity * WATT / (METRE * METRE))
            }
            /// Precalculate prefactor used in the determination of rate coefficients.
            fn rate_prefactor() -> $crate::real::Real {
                $crate::transition!(@ {
                    let gamma = $linewidth * 2.0 * $crate::constant::PI / SECOND;
                    gamma * gamma * gamma / ($saturation_intensity * WATT / (METRE * METRE) * 8.0)
                })
            }
            fn gamma() -> $crate::real::Real {
                $crate::transition!(@ $linewidth * 2.0 * $crate::constant::PI / SECOND)
            }
        }
    };
    // A value worked out in `f64` when compiling, in the units that physics works in.
    (@ $value:expr) => {{
        #[allow(unused_imports)]
        use $crate::real::unit::*;
        const VALUE: $crate::real::Real = ($value) as $crate::real::Real;
        VALUE
    }};
}
