//! The MOT of `benchmark.rs`, with photon noise, on the CPU or the GPU.
//!
//! `cargo run --release --features gpu --example gpu_mot -- <cpu|gpu> <atoms> <steps> <seed>`
//!
//! Prints the time per step to stderr, and each atom's final position, velocity and photons scattered in the last step
//! to stdout. The atoms start the same on both backends, and get the same random numbers.
use atomecs::atom::{Atom, Force, Mass, Position, Velocity};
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
use std::time::Instant;

const BEAMS: usize = 6;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let gpu = args.get(1).map(String::as_str) == Some("gpu");
    let atoms: usize = args.get(2).map_or(100_000, |s| s.parse().unwrap());
    let steps: usize = args.get(3).map_or(1000, |s| s.parse().unwrap());
    let seed: u32 = args.get(4).map_or(1, |s| s.parse().unwrap());

    let mut builder = SimulationBuilder::default();
    builder.add_plugins(LaserPlugin::<BEAMS>);
    builder.add_plugins(LaserCoolingPlugin::<Rubidium87_780D2, BEAMS>::default());
    let mut app = builder.build();
    if gpu {
        // The photons are printed at the end, outside systems.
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
    world.insert_resource(Timestep { delta: 1.0e-6 });
    world.insert_resource(atomecs::random::RandomSeed(seed));
    // `ATOMECS_ROUNDS=10` changes the rounds of Philox, to see what they cost.
    if let Ok(rounds) = std::env::var("ATOMECS_ROUNDS") {
        world.insert_resource(atomecs::random::RandomGenerator::Philox {
            rounds: rounds.parse().unwrap(),
        });
    }
    // `ATOMECS_NOISE=off` turns off photon noise, to see what random numbers cost.
    if std::env::var("ATOMECS_NOISE").as_deref() == Ok("off") {
        world.insert_resource(EmissionForceOption::Off);
        world.insert_resource(ScatteringFluctuationsOption::Off);
    } else {
        world.insert_resource(EmissionForceOption::default());
        world.insert_resource(ScatteringFluctuationsOption::default());
    }

    let velocity = Normal::new(0.0, 0.22).unwrap();
    let position = Normal::new(0.0, 1.2e-4).unwrap();
    let mut rng = StdRng::seed_from_u64(1);
    let mut sample =
        |d: &Normal<f64>| Vector3::new(d.sample(&mut rng), d.sample(&mut rng), d.sample(&mut rng));
    let batch: Vec<_> = (0..atoms)
        .map(|_| {
            (
                Position {
                    pos: sample(&position),
                },
                Velocity {
                    vel: sample(&velocity),
                },
                Force::default(),
                Mass { value: 87.0 },
                Rubidium87_780D2,
                Atom,
                NewlyCreated,
            )
        })
        .collect();
    world.spawn_batch(batch);

    let start = Instant::now();
    let mut after_first = start;
    for i in 0..steps {
        app.update();
        if i == 0 {
            after_first = Instant::now();
            if gpu {
                let g = app.world().resource::<atomecs::gpu::Gpu>();
                eprintln!(
                    "after the first step, {:?}: {:?}",
                    after_first - start,
                    g.counts
                );
            }
        }
    }
    if gpu {
        atomecs::gpu::sync(app.world_mut());
    }
    let end = Instant::now();
    eprintln!(
        "{} atoms, {steps} steps: {:.3} ms per step in all, {:.3} ms per step after the first",
        atoms,
        (end - start).as_secs_f64() * 1e3 / steps as f64,
        (end - after_first).as_secs_f64() * 1e3 / (steps - 1).max(1) as f64
    );
    if gpu {
        let g = app.world().resource::<atomecs::gpu::Gpu>();
        eprintln!("{} (64-bit integers: {}): {:?}", g.name, g.int64, g.counts);
        for s in &g.syncs {
            eprintln!("sync: {s}");
        }
        eprintln!("The step, in order:\n{}", g.graph);
    }
    let world = app.world_mut();
    let mut query = world.query_filtered::<(
        &atomecs::atom::AtomNumber,
        &Position,
        &Velocity,
        &TotalPhotonsScattered<Rubidium87_780D2>,
    ), With<Atom>>();
    let mut rows: Vec<_> = query
        .iter(world)
        .map(|(n, p, v, t)| (n.0, p.pos, v.vel, t.total))
        .collect();
    rows.sort_by_key(|r| r.0);
    for (n, p, v, photons) in rows {
        println!(
            "ATOM {n} {:e} {:e} {:e} {:e} {:e} {:e} {:e}",
            p.x, p.y, p.z, v.x, v.y, v.z, photons
        );
    }
}
