//! Random numbers for `#[per_atom]` functions. See the module of the same name in `atomecs` for how to use it.

use crate::constant::working::PI;
#[allow(unused_imports)]
use crate::real::{self, Real, Vector3, *};

cpu! {
    use crate::atom::AtomNumber;
    use crate::integrator::Step;
    use bevy::{ecs::system::SystemParam, prelude::*};

    /// Simulations with the same seed have the same random numbers. See [crate::random].
    #[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
    pub struct RandomSeed(pub u32);

    /// How random numbers are made. The same on the CPU and GPU, so that both give the same numbers.
    #[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
    pub enum RandomGenerator {
        /// Philox4x32 (Salmon et al. 2011), with this many rounds. The paper uses 10, and reports that 7 also pass its
        /// statistical tests.
        Philox { rounds: u32 },
    }
    impl Default for RandomGenerator {
        fn default() -> Self {
            RandomGenerator::Philox { rounds: 7 }
        }
    }
    impl Default for RandomSeed {
        /// A different seed each time.
        fn default() -> Self {
            RandomSeed(rand::random())
        }
    }
}

/// A source of random numbers. Use it as an argument `random: &mut Random` of a `#[per_atom]` function.
pub struct Random {
    key: [u32; 2],
    counter: [u32; 4],
    buffer: [u32; 4],
    used: usize,
    rounds: u32,
}

/// What a GPU kernel is given to make a [Random]. The counter is `[atom, step, 0, lane]`.
#[doc(hidden)]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RandomKey {
    pub seed: u32,
    pub stream: u32,
    pub atom: u32,
    pub step: u32,
    pub lane: u32,
    pub rounds: u32,
}

impl Random {
    #[inline]
    fn new(seed: u32, stream: u32, atom: u32, step: u32, lane: u32, rounds: u32) -> Self {
        Random {
            key: [seed, stream],
            counter: [atom, step, 0, lane],
            buffer: [0; 4],
            used: 4,
            rounds,
        }
    }

    #[inline]
    fn bits(&mut self) -> u32 {
        if self.used == 4 {
            self.buffer = philox(self.counter, self.key, self.rounds);
            self.counter[2] += 1;
            self.used = 0;
        }
        self.used += 1;
        self.buffer[self.used - 1]
    }

    /// A number between 0 and 1, and never either of them. Has a resolution of 2^-23, so that it is also exact in `f32`.
    #[inline]
    pub fn uniform(&mut self) -> Real {
        ((self.bits() >> 9) as Real + 0.5) / 8_388_608.0
    }

    /// A number from the normal distribution with mean 0 and standard deviation 1.
    #[inline]
    pub fn normal(&mut self) -> Real {
        // Box-Muller
        let radius = (-2.0 * self.uniform().ln()).sqrt();
        radius * (2.0 * PI * self.uniform()).cos()
    }

    /// A unit vector in a random direction.
    #[inline]
    pub fn direction(&mut self) -> Vector3 {
        let z = 2.0 * self.uniform() - 1.0;
        let radius = (1.0 - z * z).sqrt();
        let angle = 2.0 * PI * self.uniform();
        Vector3::new(radius * angle.cos(), radius * angle.sin(), z)
    }

    /// A number from the Poisson distribution. Means above 12 use a rounded normal distribution of the same mean and variance.
    #[inline]
    pub fn poisson(&mut self, mean: Real) -> Real {
        if mean > 12.0 {
            return (mean + mean.sqrt() * self.normal()).round().max(0.0);
        }
        // Add up the probabilities of 0, 1, 2, ... until they exceed a random number.
        let target = self.uniform();
        let mut probability = (-mean).exp();
        let mut sum = probability;
        let mut n = 0.0;
        // The limit is only reached through rounding.
        while target > sum && n < 60.0 {
            n += 1.0;
            probability *= mean / n;
            sum += probability;
        }
        n
    }
}

#[cfg(target_arch = "spirv")]
impl Stored for Random {
    type As = RandomKey;
    #[inline]
    fn unpack(k: &RandomKey) -> Self {
        Random::new(k.seed, k.stream, k.atom, k.step, k.lane, k.rounds)
    }
}

/// The high and low halves of the product. Kernels built with the feature `int64` (and the SPIR-V capability `Int64`) use
/// 64-bit integers, which most GPUs multiply natively.
#[cfg(any(not(target_arch = "spirv"), feature = "int64"))]
#[inline]
fn multiply(a: u32, b: u32) -> (u32, u32) {
    let product = a as u64 * b as u64;
    // Not `>> 32`: rust-gpu makes the amount a `u64`, which WGSL does not allow. Compilers turn this into a shift.
    ((product / (1 << 32)) as u32, product as u32)
}

/// The high and low halves of the product, from 16-bit pieces, as not every GPU has 64-bit integers.
#[cfg(all(target_arch = "spirv", not(feature = "int64")))]
#[inline]
fn multiply(a: u32, b: u32) -> (u32, u32) {
    let (al, ah, bl, bh) = (a & 0xffff, a >> 16, b & 0xffff, b >> 16);
    let (ll, lh, hl) = (al * bl, al * bh, ah * bl);
    let middle = (ll >> 16) + (lh & 0xffff) + (hl & 0xffff);
    (
        ah * bh + (lh >> 16) + (hl >> 16) + (middle >> 16),
        a.wrapping_mul(b),
    )
}

/// The random number generator Philox4x32, which turns a counter into random bits.
///
/// See J. K. Salmon et al., "Parallel random numbers: as easy as 1, 2, 3" (2011),
/// [doi:10.1145/2063384.2063405](https://doi.org/10.1145/2063384.2063405).
///
/// `rounds` is 10 in the paper. It reports that 7 also pass its statistical tests.
#[inline]
fn philox(mut counter: [u32; 4], mut key: [u32; 2], rounds: u32) -> [u32; 4] {
    let mut round = 0;
    while round < rounds {
        let (high_0, low_0) = multiply(0xD251_1F53, counter[0]);
        let (high_1, low_1) = multiply(0xCD9E_8D57, counter[2]);
        counter = [
            high_1 ^ counter[1] ^ key[0],
            low_1,
            high_0 ^ counter[3] ^ key[1],
            low_0,
        ];
        key[0] = key[0].wrapping_add(0x9E37_79B9);
        key[1] = key[1].wrapping_add(0xBB67_AE85);
        round += 1;
    }
    counter
}

cpu! {
    /// Creates the random numbers of a system.
    #[doc(hidden)]
    #[derive(SystemParam)]
    pub struct RandomSource<'w> {
        seed: Res<'w, RandomSeed>,
        step: Res<'w, Step>,
        generator: Option<Res<'w, RandomGenerator>>,
    }
    impl RandomSource<'_> {
        pub fn seed(&self) -> u32 {
            self.seed.0
        }
        pub fn step(&self) -> u32 {
            self.step.n as u32
        }
        pub fn rounds(&self) -> u32 {
            match self.generator.as_deref().copied().unwrap_or_default() {
                RandomGenerator::Philox { rounds } => rounds,
            }
        }
        /// `lane` is different for each laser.
        #[inline]
        pub fn get(&self, stream: u32, atom: &AtomNumber, lane: u32) -> Random {
            Random::new(self.seed.0, stream, atom.0, self.step.n as u32, lane, self.rounds())
        }
    }

    /// Identifies a function and its generic arguments, so that each gets its own random numbers. This is the FNV-1a hash.
    #[doc(hidden)]
    pub fn stream(name: &str, types: &[&str]) -> u32 {
        let mut hash = 0x811c_9dc5u32;
        for text in [name].iter().chain(types) {
            for byte in text.bytes().chain([0]) {
                hash = (hash ^ byte as u32).wrapping_mul(0x0100_0193);
            }
        }
        hash
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values published with the reference implementation, Random123.
    #[test]
    fn test_philox() {
        assert_eq!(
            philox([0; 4], [0; 2], 10),
            [0x6627_e8d5, 0xe169_c58d, 0xbc57_ac4c, 0x9b00_dbd8]
        );
        assert_eq!(
            philox([u32::MAX; 4], [u32::MAX; 2], 10),
            [0x408f_276d, 0x41c8_3b0e, 0xa20b_c7c6, 0x6d54_51fd]
        );
        assert_eq!(
            philox(
                [0x243f_6a88, 0x85a3_08d3, 0x1319_8a2e, 0x0370_7344],
                [0xa409_3822, 0x299f_31d0],
                10
            ),
            [0xd16c_fe09, 0x94fd_cceb, 0x5001_e420, 0x2412_6ea1]
        );
    }

    /// Checks mean and variance, and that successive steps are not correlated, to 4.5 standard errors.
    fn check(what: &str, mean: f64, variance: f64, f: impl Fn(&mut Random) -> f64) {
        let n = 400_000u32;
        let values: Vec<_> = (0..n)
            .map(|i| f(&mut Random::new(1, 5, i / 100, i % 100, 0, 7)))
            .collect();
        let average = |f: &dyn Fn(f64) -> f64| values.iter().map(|x| f(*x)).sum::<f64>() / n as f64;
        let error = |variance: f64| 4.5 * (variance / n as f64).sqrt();

        let m = average(&|x| x);
        assert!((m - mean).abs() < error(variance), "{what}: mean {m}");
        let v = average(&|x| (x - m).powi(2));
        let fourth = average(&|x| (x - m).powi(4));
        assert!(
            (v - variance).abs() < error(fourth - v * v),
            "{what}: variance {v}"
        );
        let products = values.windows(2).map(|w| (w[0] - m) * (w[1] - m));
        let correlation = products.sum::<f64>() / n as f64 / v;
        assert!(
            correlation.abs() < error(1.0),
            "{what}: correlation {correlation}"
        );
    }

    #[test]
    fn test_distributions() {
        check("uniform", 0.5, 1.0 / 12.0, |r| r.uniform());
        check("normal", 0.0, 1.0, |r| r.normal());
        for i in 0..3 {
            check("direction", 0.0, 1.0 / 3.0, |r| r.direction()[i]);
        }
        for mean in [0.01, 0.4, 3.0, 11.0] {
            check("poisson", mean, mean, |r| r.poisson(mean));
        }
        // Rounding adds 1/12 to the variance.
        check("poisson", 50.0, 50.0 + 1.0 / 12.0, |r| r.poisson(50.0));
        assert_eq!(Random::new(1, 5, 0, 0, 0, 7).poisson(0.0), 0.0);
    }
}
