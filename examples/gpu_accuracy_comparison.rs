//! Compares the GPU of this computer with the CPU, on the MOT of `gpu_mot.rs`. GPUs and drivers differ in how they
//! round, so a check on our computers does not cover yours.
//!
//! `cargo run --release --features gpu --example gpu_accuracy_comparison`, or with `-- --quick` for a smaller run.
//! Set `ATOMECS_GPU` to part of an adapter's name to choose a GPU, such as `llvmpipe`.
//!
//! 1. **Without noise:** the same atoms, without photon noise, on both. Trajectories should agree closely: the RMS
//!    difference in position and velocity must be below a limit.
//! 2. **With noise:** each backend with its own random numbers. Temperature, cloud size, scattering rate and the number
//!    of atoms near the centre must agree within 4 standard errors.
//! 3. **A smaller step:** the run with noise again, with half the step, to show how much the results depend on it.
//!
//! Prints progress while it runs, then a report, also saved to `gpu_accuracy_comparison.md`, to paste into an issue.
//! Exits with an error if either check fails.
use atomecs::atom::{Atom, AtomNumber, Force, Mass, Position, Velocity};
use atomecs::constant::{AMU, BOLTZCONST};
use atomecs::initiate::NewlyCreated;
use atomecs::integrator::Timestep;
use atomecs::laser::gaussian::GaussianBeam;
use atomecs::laser::LaserPlugin;
use atomecs::laser_cooling::force::EmissionForceOption;
use atomecs::laser_cooling::photons_scattered::{
    ScatteringFluctuationsOption, TotalPhotonsScattered,
};
use atomecs::laser_cooling::{CoolingLight, LaserCoolingPlugin};
use atomecs::magnetic::quadrupole::QuadrupoleField3D;
use atomecs::simulation::SimulationBuilder;
use atomecs::species::Rubidium87_780D2;
use bevy::prelude::*;
use nalgebra::Vector3;
use rand::{rngs::StdRng, SeedableRng};
use rand_distr::{Distribution, Normal};

const BEAMS: usize = 6;
const MASS_AMU: f64 = 87.0;
/// Atoms within this distance of the centre are counted
const CENTRE_RADIUS: f64 = 0.1e-3;
/// Without noise, the RMS difference between the backends after 1000 steps must be below these: 300 and 100 times what
/// an NVIDIA GTX 1650, an Intel Iris Plus and llvmpipe give (3e-12 m and 1e-8 m/s).
const MOST_RMS_POSITION_DIFFERENCE: f64 = 1e-9;
const MOST_RMS_VELOCITY_DIFFERENCE: f64 = 1e-6;
/// With noise, each statistic must agree within this many standard errors.
const MOST_STANDARD_ERRORS: f64 = 4.0;

/// One run of the MOT
struct Setup {
    atoms: usize,
    steps: usize,
    /// In seconds
    timestep: f64,
    /// Seed of the random numbers for photon noise
    seed: u32,
    noise: bool,
}

/// An atom at the end of a run
struct AtomAtEnd {
    position: Vector3<f64>,
    velocity: Vector3<f64>,
    /// Photons scattered in the last step
    photons: f64,
}

/// The adapter that ran the kernels
struct AdapterReport {
    name: String,
    driver: String,
    int64: bool,
}

/// Runs the MOT, and returns its atoms by atom number, and the adapter if on the GPU.
fn run(gpu: bool, setup: &Setup) -> (Vec<AtomAtEnd>, Option<AdapterReport>) {
    let mut builder = SimulationBuilder::default();
    builder.add_plugins(LaserPlugin::<BEAMS>);
    builder.add_plugins(LaserCoolingPlugin::<Rubidium87_780D2, BEAMS>::default());
    let mut app = builder.build();
    if gpu {
        app.add_plugins(
            atomecs::gpu::GpuPlugin::default()
                .read_on_cpu::<TotalPhotonsScattered<Rubidium87_780D2>>(),
        );
    }
    let world = app.world_mut();
    world.spawn((
        QuadrupoleField3D::gauss_per_cm(18.2, Vector3::z()),
        Position::default(),
    ));
    let radius = 66.7e-3 / 2.0_f64.sqrt();
    for (direction, polarisation) in [
        (Vector3::z(), -1),
        (-Vector3::z(), -1),
        (Vector3::x(), 1),
        (-Vector3::x(), 1),
        (Vector3::y(), 1),
        (-Vector3::y(), 1),
    ] {
        world.spawn((
            GaussianBeam {
                intersection: Vector3::zeros(),
                e_radius: radius,
                power: 0.02,
                direction,
                rayleigh_range: f64::INFINITY,
                ellipticity: 0.0,
            },
            CoolingLight::for_transition::<Rubidium87_780D2>(-3.0, polarisation),
        ));
    }
    world.insert_resource(Timestep {
        delta: setup.timestep,
    });
    world.insert_resource(atomecs::random::RandomSeed(setup.seed));
    if setup.noise {
        world.insert_resource(EmissionForceOption::default());
        world.insert_resource(ScatteringFluctuationsOption::default());
    } else {
        world.insert_resource(EmissionForceOption::Off);
        world.insert_resource(ScatteringFluctuationsOption::Off);
    }
    // The same atoms on both backends
    let velocity = Normal::new(0.0, 0.22).unwrap();
    let position = Normal::new(0.0, 1.2e-4).unwrap();
    let mut rng = StdRng::seed_from_u64(1);
    let mut sample =
        |d: &Normal<f64>| Vector3::new(d.sample(&mut rng), d.sample(&mut rng), d.sample(&mut rng));
    let batch: Vec<_> = (0..setup.atoms)
        .map(|_| {
            (
                Position {
                    pos: sample(&position),
                },
                Velocity {
                    vel: sample(&velocity),
                },
                Force::default(),
                Mass { value: MASS_AMU },
                Rubidium87_780D2,
                Atom,
                NewlyCreated,
            )
        })
        .collect();
    world.spawn_batch(batch);

    for _ in 0..setup.steps {
        app.update();
    }
    let adapter = gpu.then(|| {
        atomecs::gpu::sync(app.world_mut());
        let g = app.world().resource::<atomecs::gpu::Gpu>();
        AdapterReport {
            name: g.name.clone(),
            driver: g.driver.clone(),
            int64: g.int64,
        }
    });
    let world = app.world_mut();
    let mut query = world.query_filtered::<(
        &AtomNumber,
        &Position,
        &Velocity,
        &TotalPhotonsScattered<Rubidium87_780D2>,
    ), With<Atom>>();
    let mut atoms: Vec<_> = query
        .iter(world)
        .map(|(n, p, v, t)| {
            (
                n.0,
                AtomAtEnd {
                    position: p.pos,
                    velocity: v.vel,
                    photons: t.total,
                },
            )
        })
        .collect();
    atoms.sort_by_key(|a| a.0);
    (atoms.into_iter().map(|a| a.1).collect(), adapter)
}

/// A statistic of the atoms, and its standard error
struct Statistic {
    name: String,
    unit: &'static str,
    value: f64,
    standard_error: f64,
}

/// The mean of `values`, and its standard error
fn mean(values: &[f64]) -> (f64, f64) {
    let n = values.len() as f64;
    let mean = values.iter().sum::<f64>() / n;
    let variance = values.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0);
    (mean, (variance / n).sqrt())
}

/// The variance of `values`, and its standard error: the mean of the squared deviations
fn variance(values: &[f64]) -> (f64, f64) {
    let centre = values.iter().sum::<f64>() / values.len() as f64;
    let squares: Vec<f64> = values.iter().map(|x| (x - centre).powi(2)).collect();
    mean(&squares)
}

/// Temperature and cloud size along each axis, scattering rate, and the fraction of atoms near the centre
fn statistics(atoms: &[AtomAtEnd], timestep: f64) -> Vec<Statistic> {
    let mut out = vec![];
    for (axis, name) in ["x", "y", "z"].iter().enumerate() {
        let velocities: Vec<f64> = atoms.iter().map(|a| a.velocity[axis]).collect();
        let (v2, v2_error) = variance(&velocities);
        let kelvin_per_v2 = MASS_AMU * AMU / BOLTZCONST;
        out.push(Statistic {
            name: format!("temperature along {name}"),
            unit: "uK",
            value: v2 * kelvin_per_v2 * 1e6,
            standard_error: v2_error * kelvin_per_v2 * 1e6,
        });
    }
    for (axis, name) in ["x", "y", "z"].iter().enumerate() {
        let positions: Vec<f64> = atoms.iter().map(|a| a.position[axis]).collect();
        let (x2, x2_error) = variance(&positions);
        let size = x2.sqrt();
        out.push(Statistic {
            name: format!("cloud size along {name}"),
            unit: "um",
            value: size * 1e6,
            standard_error: x2_error / (2.0 * size) * 1e6,
        });
    }
    let photons: Vec<f64> = atoms.iter().map(|a| a.photons).collect();
    let (rate, rate_error) = mean(&photons);
    out.push(Statistic {
        name: "scattering rate".into(),
        unit: "1/us",
        value: rate / timestep * 1e-6,
        standard_error: rate_error / timestep * 1e-6,
    });
    let near: Vec<f64> = atoms
        .iter()
        .map(|a| (a.position.norm() < CENTRE_RADIUS) as u32 as f64)
        .collect();
    let (fraction, fraction_error) = mean(&near);
    out.push(Statistic {
        name: format!("atoms within {} mm", CENTRE_RADIUS * 1e3),
        unit: "%",
        value: fraction * 100.0,
        standard_error: fraction_error * 100.0,
    });
    out
}

fn rms(differences: impl Iterator<Item = f64>) -> f64 {
    let (mut total, mut n) = (0.0, 0.0);
    for d in differences {
        total += d * d;
        n += 1.0;
    }
    (total / n).sqrt()
}

fn main() {
    let quick = std::env::args().any(|a| a == "--quick");
    let (atoms, deterministic_steps, steps) = match quick {
        true => (2_000, 300, 500),
        false => (20_000, 1_000, 3_000),
    };
    let timestep = 1e-6;
    let mut passed = true;
    let mut report = String::new();
    macro_rules! out {
        ($($t:tt)*) => {{
            report += &format!($($t)*);
            report.push('\n');
        }};
    }

    out!("## AtomECS GPU accuracy comparison\n");
    out!("atomecs {}", env!("CARGO_PKG_VERSION"));

    // 1. Without noise
    let setup = Setup {
        atoms,
        steps: deterministic_steps,
        timestep,
        seed: 1,
        noise: false,
    };
    let (cpu, _) = run(false, &setup);
    let (gpu, adapter) = run(true, &setup);
    let adapter = adapter.unwrap();
    out!("GPU: {}", adapter.name);
    out!("Driver: {}", adapter.driver);
    out!(
        "Numbers in kernels: f32; positions and velocities in 64-bit fixed point; \
         64-bit integers for random numbers: {}",
        if adapter.int64 { "yes" } else { "no" }
    );
    assert_eq!(cpu.len(), gpu.len());
    let position = rms(cpu.iter().zip(&gpu).flat_map(|(a, b)| {
        (a.position - b.position)
            .iter()
            .copied()
            .collect::<Vec<_>>()
    }));
    let velocity = rms(cpu.iter().zip(&gpu).flat_map(|(a, b)| {
        (a.velocity - b.velocity)
            .iter()
            .copied()
            .collect::<Vec<_>>()
    }));
    let ok = position < MOST_RMS_POSITION_DIFFERENCE && velocity < MOST_RMS_VELOCITY_DIFFERENCE;
    passed &= ok;
    out!(
        "\n### 1. Without noise: {} atoms, {} steps of {} us\n",
        atoms,
        deterministic_steps,
        timestep * 1e6
    );
    out!("| | RMS difference | Limit |\n|---|---|---|");
    out!("| Position | {position:.2e} m | {MOST_RMS_POSITION_DIFFERENCE:.0e} m |");
    out!("| Velocity | {velocity:.2e} m/s | {MOST_RMS_VELOCITY_DIFFERENCE:.0e} m/s |");
    out!("\n{}", if ok { "PASS" } else { "FAIL" });

    // 2. With noise, and 3. with a smaller step
    let mut results = vec![];
    for (steps, timestep) in [(steps, timestep), (2 * steps, timestep / 2.0)] {
        let with_noise = |seed| Setup {
            atoms,
            steps,
            timestep,
            seed,
            noise: true,
        };
        let cpu = statistics(&run(false, &with_noise(1)).0, timestep);
        let gpu = statistics(&run(true, &with_noise(2)).0, timestep);
        results.push((steps, timestep, cpu, gpu));
    }
    for (part, (steps, timestep, cpu, gpu)) in results.iter().enumerate() {
        match part {
            0 => out!(
                "\n### 2. With noise: {} atoms, {} steps of {} us, a different seed on each\n",
                atoms,
                steps,
                timestep * 1e6
            ),
            _ => out!(
                "\n### 3. A smaller step: {} steps of {} us, for comparison only\n",
                steps,
                timestep * 1e6
            ),
        }
        out!("| | CPU | GPU | Difference / standard error |\n|---|---|---|---|");
        let mut ok = true;
        for (c, g) in cpu.iter().zip(gpu) {
            let error = c.standard_error.hypot(g.standard_error);
            // Two values with no spread, such as every atom near the centre on both, agree only if equal.
            let z = match error > 0.0 {
                true => (g.value - c.value) / error,
                false if g.value == c.value => 0.0,
                false => f64::INFINITY,
            };
            ok &= z.abs() <= MOST_STANDARD_ERRORS;
            out!(
                "| {} ({}) | {:.4} ± {:.4} | {:.4} ± {:.4} | {:+.1} |",
                c.name,
                c.unit,
                c.value,
                c.standard_error,
                g.value,
                g.standard_error,
                z
            );
        }
        if part == 0 {
            passed &= ok;
            out!(
                "\n{} (each within {MOST_STANDARD_ERRORS} standard errors)",
                if ok { "PASS" } else { "FAIL" }
            );
        }
    }
    out!("\n| Change with the smaller step | CPU | GPU |\n|---|---|---|");
    for i in 0..results[0].2.len() {
        let change = |a: &Statistic, b: &Statistic| {
            format!(
                "{:+.4} ± {:.4}",
                b.value - a.value,
                a.standard_error.hypot(b.standard_error)
            )
        };
        let (cpu, gpu) = (
            (&results[0].2, &results[1].2),
            (&results[0].3, &results[1].3),
        );
        out!(
            "| {} ({}) | {} | {} |",
            cpu.0[i].name,
            cpu.0[i].unit,
            change(&cpu.0[i], &cpu.1[i]),
            change(&gpu.0[i], &gpu.1[i])
        );
    }

    out!("\n**{}**", if passed { "PASSED" } else { "FAILED" });
    println!("\n{report}");
    std::fs::write("gpu_accuracy_comparison.md", &report)
        .expect("could not write gpu_accuracy_comparison.md");
    eprintln!("Saved to gpu_accuracy_comparison.md");
    if !passed {
        std::process::exit(1);
    }
}
