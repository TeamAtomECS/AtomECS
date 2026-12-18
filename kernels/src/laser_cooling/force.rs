//! Calculation of the forces exerted on the atom by the CoolingLight entities

use super::transition::TransitionComponent;
use super::CoolingLight;
use crate::atom::Force;
use crate::constant::working::{self as constant, HBAR};
use crate::integrator::Timestep;
use crate::laser::gaussian::GaussianBeam;
use crate::laser_cooling::photons_scattered::{ActualPhotonsScattered, TotalActualPhotonsScattered};
use crate::per_atom::{per_atom, Random};
#[allow(unused_imports)]
use crate::real::{self, *, Real, Vector3};

cpu! {
    use crate::gpu_data::{GpuData, Leaf};
    use bevy::prelude::*;
}

/// This sytem calculates the forces from absorbing photons from the CoolingLight entities.
///
/// The system assumes that the `ActualPhotonsScatteredVector` for each atom
/// s already populated with the correct terms. Furthermore, it is assumed that a
/// `CoolingLightIndex` is present and assigned for all cooling lasers, with an index
/// corresponding to the entries in the `ActualPhotonsScatteredVector` vector.
#[per_atom]
pub fn calculate_absorption_forces<T: TransitionComponent>(
    timestep: Res<Timestep>,
    #[other] cooling: &CoolingLight,
    #[other] gaussian: &GaussianBeam,
    #[linked] photons: &ActualPhotonsScattered<T>,
    force: &mut Force,
) {
    force.force += photons.scattered * HBAR / timestep.delta
        * gaussian.direction.normalize()
        * cooling.wavenumber();
}

/// A resource that indicates that the simulation should apply random forces
/// to simulate the random walk fluctuations due to spontaneous
/// emission.
#[cfg_attr(not(target_arch = "spirv"), derive(Resource))]
#[derive(Clone, Copy)]
pub enum EmissionForceOption {
    Off,
    On(EmissionForceConfiguration),
}

/// A number of photons: `u64` on the CPU, and `u32` on the GPU, which may lack 64-bit integers.
#[cfg(not(target_arch = "spirv"))]
pub type PhotonCount = u64;
/// A number of photons: `u64` on the CPU, and `u32` on the GPU, which may lack 64-bit integers.
#[cfg(target_arch = "spirv")]
pub type PhotonCount = u32;

/// A particular configuration that tells the `ApplyEmissionForceSystem` when to
/// switch over to averaged mode
#[derive(Clone, Copy)]
pub struct EmissionForceConfiguration {
    /// If the number of photons scattered by an atom during one iteration step
    /// exceeds this number, the force vector will be generated
    /// using an averaged random walk formula instead of the explicit addition of
    /// random vectors
    pub explicit_threshold: PhotonCount,
}

cpu! {
    impl Default for EmissionForceOption {
        fn default() -> Self {
            EmissionForceOption::On(EmissionForceConfiguration {
                explicit_threshold: 5,
            })
        }
    }

    /// Stored as whether it is on, then the threshold.
    impl GpuData for EmissionForceOption {
        fn size() -> usize {
            8
        }
        fn put(&self, out: &mut Vec<u8>) {
            let (on, threshold) = match self {
                Self::Off => (0, 0),
                Self::On(c) => (1, c.explicit_threshold.min(u32::MAX as u64) as u32),
            };
            on.put(1.0, None, out);
            threshold.put(1.0, None, out);
        }
        fn get(from: &mut &[u8]) -> Self {
            let (on, threshold) = (u32::get(from, 1.0, None), u32::get(from, 1.0, None));
            match on {
                0 => Self::Off,
                _ => Self::On(EmissionForceConfiguration {
                    explicit_threshold: threshold as u64,
                }),
            }
        }
    }
}
#[cfg(target_arch = "spirv")]
impl Stored for EmissionForceOption {
    type As = [u32; 2];
    #[inline]
    fn unpack(s: &[u32; 2]) -> Self {
        match s[0] {
            0 => Self::Off,
            _ => Self::On(EmissionForceConfiguration {
                explicit_threshold: s[1],
            }),
        }
    }
}

/// Calculates the force due to spontaneous emission in this simulation step.
///
/// Each photon kicks the atom in a random direction. If there are many, a single random vector represents their sum.
/// See [EmissionForceConfiguration].
#[per_atom(filter = With<T>)]
pub fn calculate_emission_forces<T: TransitionComponent>(
    random: &mut Random,
    option: Res<EmissionForceOption>,
    timestep: Res<Timestep>,
    photons: &TotalActualPhotonsScattered<T>,
    force: &mut Force,
) {
    let EmissionForceOption::On(configuration) = option else {
        return;
    };
    let total = photons.total as PhotonCount;
    let omega = 2.0 * constant::PI * T::frequency();
    let force_one_kick = HBAR * omega / constant::C / timestep.delta;
    if total > configuration.explicit_threshold {
        // see HSIUNG, HSIUNG,GORDUS,1960, A Closed General Solution of the Probability Distribution Function for
        //Three-Dimensional Random Walk Processes*
        let standard_deviation = force_one_kick * (total as Real / 3.0).sqrt();
        force.force +=
            standard_deviation * Vector3::new(random.normal(), random.normal(), random.normal());
    } else {
        // explicit random walk implementation
        let mut kick = 0;
        while kick < total {
            force.force += force_one_kick * random.direction();
            kick += 1;
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::CoolingLight;
    use super::*;
    use crate::constant::{HBAR, PI};
    use crate::atom::Atom;
    use crate::integrator::{AtomECSBatchStrategy, Step};
    use crate::laser::index::LaserIndex;
    use crate::laser_cooling::photons_scattered::ActualPhotonsScatteredVector;
    use crate::laser_cooling::transition::AtomicTransition;
    use crate::random::RandomSeed;
    use crate::species::Strontium88_461;
    use assert_approx_eq::assert_approx_eq;
    extern crate nalgebra;
    use crate::laser::gaussian;
    use nalgebra::Vector3;

    const LASER_COUNT: usize = 4;

    /// Tests the correct implementation of the `CalculateAbsorptionForceSystem`
    #[test]
    fn test_calculate_absorption_forces_system() {
        let mut app = App::new();

        let time_delta = 1.0e-5;
        app.insert_resource(AtomECSBatchStrategy::default());
        app.insert_resource(Timestep { delta: time_delta });

        let wavelength = Strontium88_461::wavelength();
        app.world_mut()
            .spawn(CoolingLight {
                polarization: 1,
                wavelength,
            })
            .insert(LaserIndex {
                index: 0,
                initiated: true,
            })
            .insert(GaussianBeam {
                direction: Vector3::new(1.0, 0.0, 0.0),
                intersection: Vector3::new(0.0, 0.0, 0.0),
                e_radius: 2.0,
                power: 1.0,
                rayleigh_range: gaussian::calculate_rayleigh_range(&wavelength, &2.0),
                ellipticity: 0.0,
            });

        let number_scattered = 1_000_000.0;
        let mut aps = ActualPhotonsScattered::<Strontium88_461>::default();
        aps.scattered = number_scattered;

        let atom1 = app
            .world_mut()
            .spawn(ActualPhotonsScatteredVector {
                contents: [aps; LASER_COUNT],
            })
            .insert(Atom)
            .insert(Force::default())
            .id();

        app.add_systems(Update, calculate_absorption_forces::<LASER_COUNT, Strontium88_461>);
        app.update();

        let actual_force_x = number_scattered * HBAR * 2. * PI / wavelength / time_delta;
        assert_approx_eq!(
            app.world()
                .entity(atom1)
                .get::<Force>()
                .expect("entity not found")
                .force[0],
            actual_force_x,
            1e-20_f64
        );
    }

    /// The spread in force along each axis, for atoms which scatter a number of photons.
    fn emission_force(photons: f64) -> Vector3<f64> {
        const ATOMS: usize = 100_000;
        let mut app = App::new();
        app.insert_resource(AtomECSBatchStrategy::default());
        app.insert_resource(Timestep { delta: 1.0e-5 });
        app.insert_resource(Step::default());
        app.insert_resource(RandomSeed(1));
        app.insert_resource(EmissionForceOption::default());
        let mut total = TotalActualPhotonsScattered::<Strontium88_461>::default();
        total.total = photons;
        app.world_mut()
            .spawn_batch((0..ATOMS).map(move |_| (Atom, Strontium88_461, total, Force::default())));
        app.add_systems(Update, calculate_emission_forces::<Strontium88_461>);
        app.update();
        let mut query = app.world_mut().query::<&Force>();
        let sum: Vector3<f64> = query
            .iter(app.world())
            .map(|f| f.force.component_mul(&f.force))
            .sum();
        (sum / ATOMS as f64).map(f64::sqrt)
    }

    /// The kicks of `n` photons add up to a random walk, whether they are calculated one by one or together.
    #[test]
    fn test_emission_forces() {
        let kick = HBAR * 2. * PI / Strontium88_461::wavelength() / 1.0e-5;
        for photons in [1.0, 5.0, 6.0, 1_000_000.0] {
            let expected = kick * (photons / 3.0_f64).sqrt();
            for spread in emission_force(photons).iter() {
                assert!(
                    (spread / expected - 1.0).abs() < 0.01,
                    "{} is not {}",
                    spread,
                    expected
                );
            }
        }
        assert_eq!(emission_force(0.0), Vector3::zeros());
    }
}
