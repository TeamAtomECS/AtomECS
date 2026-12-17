//! Benchmark simulation as a reference for AtomECS performance: rubidium atoms in a magneto-optical trap.
//!
//! If `benchmark.json` exists, runs the [BenchmarkConfiguration] in it and writes the [BenchmarkResult] to
//! `benchmark_result.txt`. Otherwise runs a set of benchmarks, on the CPU and the GPU, with one thread and with all of
//! them, for 10k atoms (5000 steps), 100k atoms (1000 steps) and 1M atoms (100 steps), and prints a JSON list of
//! [BenchmarkRun]s, which it also writes to `benchmark_results.json`.
//!
//! The GPU runs need the `gpu` feature: `cargo run --release --features gpu --example benchmark`.

extern crate atomecs as lib;
extern crate nalgebra;

use bevy::app::TaskPoolThreadAssignmentPolicy;
use bevy::prelude::*;
use lib::atom::{Atom, Force, Mass, Position, Velocity};
use lib::initiate::NewlyCreated;
use lib::integrator::Timestep;
use lib::laser::gaussian::GaussianBeam;
use lib::laser::LaserPlugin;
use lib::laser_cooling::force::EmissionForceOption;
use lib::laser_cooling::photons_scattered::ScatteringFluctuationsOption;
use lib::laser_cooling::{CoolingLight, LaserCoolingPlugin};
use lib::magnetic::quadrupole::QuadrupoleField3D;
use lib::species::Rubidium87_780D2;
use nalgebra::Vector3;
use rand_distr::{Distribution, Normal};
use std::fs::read_to_string;
use std::fs::File;
use std::process::{Command, Stdio};
use std::time::Instant;

extern crate serde;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct BenchmarkConfiguration {
    /// The number of threads that run systems on the CPU
    pub n_threads: usize,
    pub n_atoms: i32,
    /// The number of steps to time, after as many steps of warm-up
    pub n_steps: i32,
    /// Whether to run on the GPU. `None` is the same as `false`: on the CPU.
    pub gpu_accelerated: Option<bool>,
}
impl Default for BenchmarkConfiguration {
    fn default() -> Self {
        BenchmarkConfiguration {
            n_atoms: 10000,
            n_threads: 12,
            n_steps: 5000,
            gpu_accelerated: None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct BenchmarkResult {
    /// The time taken by the timed steps, after warm-up, in s
    pub time: f64,
    /// The mean time of a step, in ms
    pub ms_per_step: f64,
    /// The mean time of a step for each atom, in ns
    pub ns_per_atom_step: f64,
    /// What the GPU backend spent its time on. `None` on the CPU.
    pub gpu: Option<GpuStepTimings>,
}

/// What the GPU backend spent each step on, on average
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct GpuStepTimings {
    /// The name of the GPU
    pub adapter: String,
    /// Whether the GPU has 64-bit integers, and so uses the faster kernels for random numbers
    pub int64: bool,
    /// Time sending work to the GPU in each step, including waits, in ms
    pub ms_sending_per_step: f64,
    /// Time the CPU waited for the GPU in each step, in ms
    pub ms_waiting_per_step: f64,
    /// Kernels run in each step
    pub kernels_per_step: f64,
}

/// One benchmark run: what was run, and how long it took
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct BenchmarkRun {
    pub configuration: BenchmarkConfiguration,
    /// `None` if the run failed
    pub result: Option<BenchmarkResult>,
}

const BEAM_NUMBER: usize = 6;

/// Runs `config.n_steps` steps of warm-up, then times `config.n_steps` steps, so that the time is that of steps in
/// the steady state.
pub fn benchmark(config: BenchmarkConfiguration) -> BenchmarkResult {
    let gpu_accelerated = config.gpu_accelerated.unwrap_or(false);

    let mut app = App::new();
    app.add_plugins(LaserPlugin::<{ BEAM_NUMBER }>);
    app.add_plugins(LaserCoolingPlugin::<Rubidium87_780D2, { BEAM_NUMBER }>::default());
    app.add_plugins(DefaultPlugins.set(TaskPoolPlugin {
        task_pool_options: TaskPoolOptions {
            // Exactly `n_threads` for systems. Bevy's other pools, for IO and async tasks, are idle.
            compute: TaskPoolThreadAssignmentPolicy {
                min_threads: config.n_threads,
                max_threads: config.n_threads,
                percent: 1.0,
                on_thread_spawn: None,
                on_thread_destroy: None,
            },
            ..default()
        },
    }));
    app.add_plugins(atomecs::integrator::IntegrationPlugin);
    app.add_plugins(atomecs::initiate::InitiatePlugin);
    app.add_plugins(atomecs::magnetic::MagneticsPlugin);
    app.add_plugins(atomecs::destructor::DestroyAtomsPlugin);
    app.add_plugins(atomecs::sim_region::SimulationRegionPlugin);
    if gpu_accelerated {
        #[cfg(feature = "gpu")]
        app.add_plugins(atomecs::gpu::GpuPlugin::default());
        #[cfg(not(feature = "gpu"))]
        panic!("`gpu_accelerated` needs the `gpu` feature: run with `--features gpu`");
    }

    // Create magnetic field.
    app.world_mut()
        .spawn(QuadrupoleField3D::gauss_per_cm(18.2, Vector3::z()))
        .insert(Position {
            pos: Vector3::new(0.0, 0.0, 0.0),
        });

    // Create cooling lasers.
    let detuning = -3.0;
    let power = 0.02;
    let radius = 66.7e-3 / (2.0_f64.sqrt());
    let beam_centre = Vector3::new(0.0, 0.0, 0.0);
    for (direction, polarization) in [
        (Vector3::new(0.0, 0.0, 1.0), -1),
        (Vector3::new(0.0, 0.0, -1.0), -1),
        (Vector3::new(-1.0, 0.0, 0.0), 1),
        (Vector3::new(1.0, 0.0, 0.0), 1),
        (Vector3::new(0.0, 1.0, 0.0), 1),
        (Vector3::new(0.0, -1.0, 0.0), 1),
    ] {
        app.world_mut()
            .spawn(GaussianBeam {
                intersection: beam_centre,
                e_radius: radius,
                power,
                direction,
                rayleigh_range: f64::INFINITY,
                ellipticity: 0.0,
            })
            .insert(CoolingLight::for_transition::<Rubidium87_780D2>(
                detuning,
                polarization,
            ));
    }

    // Define timestep
    app.world_mut().insert_resource(Timestep { delta: 1.0e-6 });

    let vel_dist = Normal::new(0.0, 0.22).unwrap();
    let pos_dist = Normal::new(0.0, 1.2e-4).unwrap();
    let mut rng = rand::rng();

    // Add atoms
    for _ in 0..config.n_atoms {
        app.world_mut()
            .spawn(Position {
                pos: Vector3::new(
                    pos_dist.sample(&mut rng),
                    pos_dist.sample(&mut rng),
                    pos_dist.sample(&mut rng),
                ),
            })
            .insert(Velocity {
                vel: Vector3::new(
                    vel_dist.sample(&mut rng),
                    vel_dist.sample(&mut rng),
                    vel_dist.sample(&mut rng),
                ),
            })
            .insert(Force::default())
            .insert(Mass { value: 87.0 })
            .insert(Rubidium87_780D2)
            .insert(Atom)
            .insert(NewlyCreated);
    }

    // Enable fluctuation options
    //  * Allow photon numbers to fluctuate.
    //  * Allow random force from emission of photons.
    app.world_mut()
        .insert_resource(EmissionForceOption::default());
    app.world_mut()
        .insert_resource(ScatteringFluctuationsOption::default());

    for _ in 0..config.n_steps {
        app.update();
    }
    wait_for_gpu(&mut app, gpu_accelerated);

    let counts_before = gpu_counts(&app);
    let loop_start = Instant::now();
    for _ in 0..config.n_steps {
        app.update();
    }
    wait_for_gpu(&mut app, gpu_accelerated);
    let time = loop_start.elapsed().as_secs_f64();

    let n_steps = config.n_steps as f64;
    BenchmarkResult {
        time,
        ms_per_step: time / n_steps * 1e3,
        ns_per_atom_step: time / n_steps / config.n_atoms.max(1) as f64 * 1e9,
        gpu: gpu_step_timings(&app, counts_before, n_steps),
    }
}

#[cfg(feature = "gpu")]
type GpuCounts = Option<atomecs::gpu::Counts>;
#[cfg(not(feature = "gpu"))]
type GpuCounts = ();

/// What the GPU backend has done so far, if it runs the simulation
#[cfg(feature = "gpu")]
fn gpu_counts(app: &App) -> GpuCounts {
    app.world()
        .get_resource::<atomecs::gpu::Gpu>()
        .map(|gpu| gpu.counts.clone())
}
#[cfg(not(feature = "gpu"))]
fn gpu_counts(_app: &App) -> GpuCounts {}

/// What the GPU backend did in each of the `n_steps` steps since `before`
#[cfg(feature = "gpu")]
fn gpu_step_timings(app: &App, before: GpuCounts, n_steps: f64) -> Option<GpuStepTimings> {
    let gpu = app.world().get_resource::<atomecs::gpu::Gpu>()?;
    let (before, after) = (before?, &gpu.counts);
    Some(GpuStepTimings {
        adapter: gpu.name.clone(),
        int64: gpu.int64,
        ms_sending_per_step: (after.flushing - before.flushing).as_secs_f64() / n_steps * 1e3,
        ms_waiting_per_step: (after.waited - before.waited).as_secs_f64() / n_steps * 1e3,
        kernels_per_step: (after.dispatched - before.dispatched) as f64 / n_steps,
    })
}
#[cfg(not(feature = "gpu"))]
fn gpu_step_timings(_app: &App, _before: GpuCounts, _n_steps: f64) -> Option<GpuStepTimings> {
    None
}

/// Waits for the GPU to finish the steps given to it, so that they are timed.
#[cfg(feature = "gpu")]
fn wait_for_gpu(app: &mut App, gpu_accelerated: bool) {
    if gpu_accelerated {
        atomecs::gpu::sync(app.world_mut());
    }
}
#[cfg(not(feature = "gpu"))]
fn wait_for_gpu(_app: &mut App, _gpu_accelerated: bool) {}

/// The argument that makes this program run one benchmark, given as JSON in the next argument, and print its result.
const RUN_ONE: &str = "--run-one";
/// Marks the line of output that holds the result of a benchmark run with [RUN_ONE].
const RESULT_MARKER: &str = "benchmark result: ";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 3 && args[1] == RUN_ONE {
        let result = benchmark(serde_json::from_str(&args[2]).unwrap());
        println!("{RESULT_MARKER}{}", serde_json::to_string(&result).unwrap());
        return;
    }
    //Load configuration if one exists.
    match read_to_string("benchmark.json") {
        Ok(json_str) => {
            let configuration: BenchmarkConfiguration = serde_json::from_str(&json_str).unwrap();
            let result = benchmark(configuration);
            println!(
                "Simulation loop completed in {} ms.",
                (result.time * 1e3) as u64
            );
            serde_json::to_writer(
                File::create("benchmark_result.txt").expect("Could not open output file."),
                &result,
            )
            .expect("Could not write output file.");
        }
        Err(_) => benchmark_table(),
    }
}

/// Runs the benchmarks for each number of atoms, number of threads and backend, and prints the results as a JSON
/// list, which it also writes to `benchmark_results.json`.
fn benchmark_table() {
    let max_threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    println!("Each benchmark runs as many steps of warm-up as it times.");
    if cfg!(not(feature = "gpu")) {
        println!("Skipping the GPU, which needs `--features gpu`.");
    }
    let mut runs = vec![];
    // Fewer steps for more atoms, so that the largest runs finish in minutes.
    for (n_atoms, n_steps) in [(10_000, 5000), (100_000, 1000), (1_000_000, 100)] {
        for n_threads in [1, max_threads] {
            for gpu_accelerated in [false, true] {
                if gpu_accelerated && cfg!(not(feature = "gpu")) {
                    continue;
                }
                let configuration = BenchmarkConfiguration {
                    n_threads,
                    n_atoms,
                    n_steps,
                    gpu_accelerated: Some(gpu_accelerated),
                };
                let result = benchmark_in_new_process(configuration.clone());
                println!(
                    "{} with {n_threads} thread{}, {n_atoms} atoms: {}",
                    if gpu_accelerated { "GPU" } else { "CPU" },
                    if n_threads == 1 { "" } else { "s" },
                    result.as_ref().map_or("failed".to_string(), |r| format!(
                        "{:.3} ms per step",
                        r.ms_per_step
                    ))
                );
                runs.push(BenchmarkRun {
                    configuration,
                    result,
                });
            }
        }
    }
    let json = serde_json::to_string_pretty(&runs).unwrap();
    println!("{json}");
    std::fs::write("benchmark_results.json", json)
        .expect("Could not write benchmark_results.json.");
}

/// Runs [benchmark] in a new process of this program. Bevy makes its pool of threads once in each process, so a
/// process can only run benchmarks with one number of threads. `None` if the benchmark failed.
fn benchmark_in_new_process(config: BenchmarkConfiguration) -> Option<BenchmarkResult> {
    let output = Command::new(std::env::current_exe().unwrap())
        .arg(RUN_ONE)
        .arg(serde_json::to_string(&config).unwrap())
        .stderr(Stdio::inherit())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let result = stdout
        .lines()
        .find_map(|line| line.strip_prefix(RESULT_MARKER))
        .map(|json| serde_json::from_str(json).unwrap());
    if result.is_none() {
        eprintln!(
            "The benchmark {config:?} failed ({}):\n{stdout}",
            output.status
        );
    }
    result
}
