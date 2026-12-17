//! Caesium atoms in a magneto-optical trap and a harmonic trap, on the GPU. AtomECS has neither the caesium transition
//! nor the harmonic trap: both are in `kernels`, which `build.rs` compiles into GPU kernels.
//!
//! `cargo run --release` runs on the GPU, `cargo run --release -- cpu` on the CPU.
use atomecs::atom::{Atom, Force, Mass, Position, Velocity};
use atomecs::gpu::GpuPlugin;
use atomecs::integrator::Timestep;
use atomecs::laser::gaussian::GaussianBeam;
use atomecs::laser::LaserPlugin;
use atomecs::laser_cooling::{CoolingLight, LaserCoolingPlugin};
use atomecs::magnetic::quadrupole::QuadrupoleField3D;
use atomecs::schedule::SimulationSet;
use atomecs::simulation::SimulationBuilder;
use bevy::prelude::*;
use custom_kernels_physics::{apply_harmonic_trap_force, Caesium133_852D2, HarmonicTrap};
use nalgebra::Vector3;

const BEAMS: usize = 6;

/// The mean distance of the atoms from the centre after `steps` steps, in m, with a harmonic trap of `stiffness` in
/// N/m.
pub fn run(gpu: bool, stiffness: f64, atoms: u32, steps: usize) -> f64 {
    let mut builder = SimulationBuilder::default();
    builder.add_plugins(LaserPlugin::<BEAMS>);
    builder.add_plugins(LaserCoolingPlugin::<Caesium133_852D2, BEAMS>::default());
    let mut app = builder.build();
    app.add_systems(
        Update,
        apply_harmonic_trap_force.in_set(SimulationSet::Forces),
    );
    app.insert_resource(HarmonicTrap { stiffness });
    if gpu {
        app.add_plugins(
            GpuPlugin::default().with_kernels(atomecs::include_kernels!("custom_kernels_physics")),
        );
    }
    app.insert_resource(Timestep { delta: 1e-6 });
    let world = app.world_mut();
    world.spawn((
        QuadrupoleField3D::gauss_per_cm(15.0, Vector3::z()),
        Position::default(),
    ));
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
                e_radius: 0.01,
                power: 0.02,
                direction,
                rayleigh_range: f64::INFINITY,
                ellipticity: 0.0,
            },
            CoolingLight::for_transition::<Caesium133_852D2>(-2.0, polarisation),
        ));
    }
    for i in 0..atoms {
        let r = |k: u32| ((i * 7919 + k * 104729) % 1009) as f64 / 504.5 - 1.0;
        world.spawn((
            Atom,
            Caesium133_852D2,
            Force::default(),
            Mass { value: 133.0 },
            Position {
                pos: Vector3::new(r(1), r(2), r(3)) * 1e-3,
            },
            Velocity {
                vel: Vector3::new(r(4), r(5), r(6)),
            },
        ));
    }
    for _ in 0..steps {
        app.update();
    }
    if gpu {
        atomecs::gpu::sync(app.world_mut());
        let gpu = app.world().resource::<atomecs::gpu::Gpu>();
        println!("ran on {}, with 64-bit integers: {}", gpu.name, gpu.int64);
    }
    let world = app.world_mut();
    let distances: Vec<f64> = world
        .query_filtered::<&Position, With<Atom>>()
        .iter(world)
        .map(|p| p.pos.norm())
        .collect();
    distances.iter().sum::<f64>() / distances.len() as f64
}

fn main() {
    let gpu = !std::env::args().any(|a| a == "cpu");
    // About 1 kHz for caesium.
    let distance = run(gpu, 1e-17, 10_000, 2_000);
    println!(
        "{}: mean distance from the centre after 2 ms: {:.4} mm",
        if gpu { "GPU" } else { "CPU" },
        distance * 1e3
    );
}

#[cfg(test)]
mod tests {
    use super::run;

    /// Both backends agree, and the trap made by the kernels of this crate changes where the atoms go.
    #[test]
    fn gpu_matches_cpu() {
        let (cpu, gpu) = (run(false, 1e-17, 2_000, 500), run(true, 1e-17, 2_000, 500));
        assert!((cpu - gpu).abs() < 0.02 * cpu, "CPU {cpu} m, GPU {gpu} m");
        let untrapped = run(true, 0.0, 2_000, 500);
        assert!(
            (gpu - untrapped).abs() > 0.1 * untrapped,
            "trapped {gpu} m, untrapped {untrapped} m"
        );
    }
}
