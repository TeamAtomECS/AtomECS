//! Shift in an atom's transition frequency due to a magnetic field (zeeman effect)
use super::transition::TransitionComponent;
use crate::constant::working::HBAR;
use crate::magnetic::MagneticFieldSampler;
use crate::per_atom::{gpu_component, per_atom};
#[allow(unused_imports)]
use crate::real::{self, *, Real, Vector3};

cpu! {
    use core::marker::PhantomData;
    use bevy::prelude::*;
    use serde::Serialize;
}

/// Represents the (angular) Zeeman shift of the atom depending on the magnetic field it experiences
#[gpu_component]
#[derive(Clone, Copy, Serialize, Component)]
pub struct ZeemanShiftSampler<T>
where
    T: TransitionComponent,
{
    /// Zeemanshift for sigma plus transition in rad/s
    #[gpu(unit = 1.0 / SECOND)]
    pub sigma_plus: Real,
    /// Zeemanshift for sigma minus transition in rad/s
    #[gpu(unit = 1.0 / SECOND)]
    pub sigma_minus: Real,
    /// Zeemanshift for pi transition in rad/s
    #[gpu(unit = 1.0 / SECOND)]
    pub sigma_pi: Real,
    phantom: PhantomData<T>,
}

cpu! {
    impl<T> Default for ZeemanShiftSampler<T>
    where
        T: TransitionComponent,
    {
        fn default() -> Self {
            ZeemanShiftSampler::<T> {
                sigma_plus: f64::NAN,
                sigma_minus: f64::NAN,
                sigma_pi: f64::NAN,
                phantom: PhantomData,
            }
        }
    }
}

/// Calculates the Zeeman shift for each atom.
#[per_atom(filter = With<T>)]
pub fn calculate_zeeman_shift<T: TransitionComponent>(
    zeeman: &mut ZeemanShiftSampler<T>,
    magnetic_field: &MagneticFieldSampler,
) {
    zeeman.sigma_plus = T::mup() / HBAR * magnetic_field.magnitude;
    zeeman.sigma_minus = T::mum() / HBAR * magnetic_field.magnitude;
    zeeman.sigma_pi = T::muz() / HBAR * magnetic_field.magnitude;
}

#[cfg(test)]
pub mod tests {

    use crate::atom::Atom;
    use crate::integrator::AtomECSBatchStrategy;
    use super::*;
    use crate::{
        constant::HBAR, laser_cooling::transition::AtomicTransition, species::Strontium88_461,
    };
    use assert_approx_eq::assert_approx_eq;
    use nalgebra::{Matrix3, Vector3};

    #[test]
    fn test_calculate_zeeman_shift_system() {
        let mut app = App::new();
        app.insert_resource(AtomECSBatchStrategy::default());
        let atom = app
            .world_mut()
            .spawn(MagneticFieldSampler {
                field: Vector3::new(0.0, 0.0, 1.0),
                magnitude: 1.0,
                gradient: Vector3::new(0.0, 0.0, 0.0),
                jacobian: Matrix3::zeros(),
            })
            .insert(Atom)
            .insert(ZeemanShiftSampler::<Strontium88_461>::default())
            .insert(Strontium88_461)
            .id();

        app.add_systems(Update, calculate_zeeman_shift::<Strontium88_461>);
        app.update();

        let result = app
            .world()
            .entity(atom)
            .get::<ZeemanShiftSampler<Strontium88_461>>()
            .expect("entity not found");

        assert_approx_eq!(
            result.sigma_plus,
            Strontium88_461::mup() / HBAR * 1.0,
            1e-5_f64
        );

        assert_approx_eq!(
            result.sigma_minus,
            Strontium88_461::mum() / HBAR * 1.0,
            1e-5_f64
        );
        assert_approx_eq!(
            result.sigma_pi,
            Strontium88_461::muz() / HBAR * 1.0,
            1e-5_f64
        );
    }
}
