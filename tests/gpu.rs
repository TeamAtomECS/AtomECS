//! Runs every kind of force on both backends and checks that atoms end up in the same place: without random numbers,
//! and with photon noise, from the same seed, as both backends draw the same random numbers.
//!
//! Needs a GPU, or a software one: `ATOMECS_GPU=llvmpipe cargo test --features gpu --test gpu`.
use atomecs::atom::*;
use atomecs::dipole::*;
use atomecs::gravity::GravityConfiguration;
use atomecs::initiate::NewlyCreated;
use atomecs::integrator::Timestep;
use atomecs::laser::{frame::Frame, gaussian::*, *};
use atomecs::laser_cooling::force::EmissionForceOption;
use atomecs::laser_cooling::photons_scattered::ScatteringFluctuationsOption;
use atomecs::laser_cooling::*;
use atomecs::magnetic::{force::MagneticDipole, quadrupole::*, uniform::*};
use atomecs::simulation::SimulationBuilder;
use atomecs::species::*;
use bevy::prelude::*;
use nalgebra::{Unit, Vector3 as V};

const N: usize = 9;
const STEPS: usize = 300;

/// Final positions and velocities, by atom number. `photon_noise`: whether atoms scatter a random number of photons
/// from each laser, and emit them in random directions.
fn run(gpu: bool, photon_noise: bool) -> Vec<(V<f64>, V<f64>)> {
    let mut b = SimulationBuilder::default();
    b.add_plugins(LaserPlugin::<N>);
    b.add_plugins(LaserCoolingPlugin::<Rubidium87_780D2, N>::default());
    b.add_plugins(LaserCoolingPlugin::<Strontium88_461, N>::default());
    b.add_plugins(DipolePlugin::<N>);
    let mut app = b.build();
    if gpu {
        app.add_plugins(atomecs::gpu::GpuPlugin::default());
    }
    app.insert_resource(Timestep { delta: 1e-6 });
    app.insert_resource(atomecs::random::RandomSeed(1));
    if photon_noise {
        app.insert_resource(ScatteringFluctuationsOption::On);
        app.insert_resource(EmissionForceOption::default());
    } else {
        app.insert_resource(ScatteringFluctuationsOption::Off);
        app.insert_resource(EmissionForceOption::Off);
    }
    app.insert_resource(GravityConfiguration {
        apply_gravity: true,
    });
    let w = app.world_mut();
    w.spawn((
        QuadrupoleField3D::gauss_per_cm(18.2, V::z()),
        Position::default(),
    ));
    w.spawn((
        QuadrupoleField2D::gauss_per_cm(
            3.0,
            Unit::new_normalize(V::z()),
            Unit::new_normalize(V::x()),
        ),
        Position {
            pos: V::new(1e-4, 0.0, 0.0),
        },
    ));
    w.spawn((
        UniformMagneticField::gauss(V::new(0.1, 0.2, 0.0)),
        Position::default(),
    ));
    let beam = |d: V<f64>| GaussianBeam {
        intersection: V::new(1e-4, 0.0, 2e-4),
        e_radius: 0.01,
        power: 0.02,
        direction: d,
        rayleigh_range: 5.0,
        ellipticity: 0.0,
    };
    let mut lasers = vec![];
    for (d, p) in [
        (V::x(), 1),
        (-V::x(), 1),
        (V::y(), 1),
        (-V::y(), 1),
        (V::z(), -1),
        (-V::z(), -1),
    ] {
        lasers.push(
            w.spawn((
                beam(d),
                CoolingLight::for_transition::<Rubidium87_780D2>(-6.0, p),
            ))
            .id(),
        );
    }
    w.entity_mut(lasers[0])
        .insert(CircularMask { radius: 2e-4 });
    w.entity_mut(lasers[1]).insert((
        Frame::from_direction(-V::x(), V::y()),
        GaussianBeam {
            ellipticity: 0.5,
            ..beam(-V::x())
        },
    ));
    w.spawn((
        beam(V::x()),
        CoolingLight::for_transition::<Strontium88_461>(-20.0, 1),
    ));
    w.spawn((
        GaussianBeam {
            e_radius: 60e-6,
            power: 5.0,
            ..beam(V::y())
        },
        DipoleLight {
            wavelength: 1064e-9,
        },
        RequiresIntensityGradientCalculation,
        Frame::from_direction(V::y(), V::x()),
    ));
    for i in 0..200u32 {
        let r = |k: u32| ((i * 7919 + k * 104729) % 1009) as f64 / 504.5 - 1.0;
        let mut a = w.spawn((
            Atom,
            NewlyCreated,
            Force::default(),
            Mass { value: 87.0 },
            Position {
                pos: V::new(r(1), r(2), r(3)) * 5e-4,
            },
            Velocity {
                vel: V::new(r(4), r(5), r(6)),
            },
        ));
        if i % 2 == 0 {
            a.insert(Rubidium87_780D2);
        } else {
            a.insert(Strontium88_461);
        }
        if i % 3 == 0 {
            a.insert(Polarizability::calculate_for(1064e-9, 461e-9, 32e6));
        }
        if i % 5 == 0 {
            a.insert(MagneticDipole { mFgF: 1.0 });
        }
    }
    for i in 0..STEPS {
        // Lasers come and go.
        if i == STEPS / 3 {
            app.world_mut().despawn(lasers[2]);
        }
        if i == 2 * STEPS / 3 {
            app.world_mut().spawn((
                beam(V::y()),
                CoolingLight::for_transition::<Rubidium87_780D2>(-8.0, 1),
            ));
        }
        app.update();
    }
    if gpu {
        atomecs::gpu::sync(app.world_mut());
    }
    let w = app.world_mut();
    let mut q = w.query_filtered::<(&AtomNumber, &Position, &Velocity), With<Atom>>();
    let mut v: Vec<_> = q.iter(w).map(|(n, p, v)| (n.0, p.pos, v.vel)).collect();
    v.sort_by_key(|x| x.0);
    v.into_iter().map(|(_, p, v)| (p, v)).collect()
}

/// The largest difference in position and in velocity between two runs, of any atom along any axis
fn largest_difference(a: &[(V<f64>, V<f64>)], b: &[(V<f64>, V<f64>)]) -> (f64, f64) {
    assert_eq!(a.len(), b.len());
    let mut largest = (0.0f64, 0.0f64);
    for ((p, v), (q, u)) in a.iter().zip(b) {
        largest.0 = largest.0.max((p - q).amax());
        largest.1 = largest.1.max((v - u).amax());
    }
    largest
}

#[test]
fn gpu_matches_cpu() {
    let (position, velocity) = largest_difference(&run(false, false), &run(true, false));
    println!("largest difference: {position:e} m, {velocity:e} m/s");
    // Atoms move by up to a few mm, at up to about 10 m/s. f32 keeps about 7 digits.
    assert!(position < 1e-8, "positions differ by {position:e} m");
    assert!(velocity < 1e-5, "velocities differ by {velocity:e} m/s");
}

/// Both backends draw the same random numbers from the same seed, so photon noise must not part their atoms.
#[test]
fn gpu_matches_cpu_with_photon_noise() {
    let cpu = run(false, true);
    let (position, velocity) = largest_difference(&cpu, &run(true, true));
    println!("largest difference with photon noise: {position:e} m, {velocity:e} m/s");
    assert!(position < 1e-8, "positions differ by {position:e} m");
    // Each photon kicks an atom by about 6 mm/s, so an atom given a different number of photons, or kicked a different
    // way, fails. Rounding grows more than without noise: up to 2e-5 m/s on an Intel Iris Plus.
    assert!(velocity < 1e-4, "velocities differ by {velocity:e} m/s");
    let (_, noise) = largest_difference(&cpu, &run(false, false));
    assert!(
        noise > 0.01,
        "photon noise changed velocities by only {noise:e} m/s"
    );
}

/// Positions of the atoms that a CPU system sees at the start of each step, by atom number
#[derive(Resource, Default)]
struct Seen(Vec<Vec<(u32, V<f64>)>>);

fn see(atoms: Query<(&AtomNumber, &Position), With<Atom>>, mut seen: ResMut<Seen>) {
    let mut now: Vec<_> = atoms.iter().map(|(n, p)| (n.0, p.pos)).collect();
    now.sort_by_key(|x| x.0);
    seen.0.push(now);
}

/// The atoms that [replace] made, oldest first
#[derive(Resource, Default)]
struct Made(std::collections::VecDeque<Entity>, u32);

/// Removes the two oldest atoms and makes two new ones, as an atom source and a region would, without looking at atoms.
fn replace(mut made: ResMut<Made>, mut commands: Commands) {
    for _ in 0..2 {
        if let Some(e) = made.0.pop_front() {
            commands.entity(e).despawn();
        }
    }
    for _ in 0..2 {
        made.1 += 1;
        let x = made.1 as f64 * 1e-5;
        let e = commands
            .spawn((
                Atom,
                NewlyCreated,
                Force::default(),
                Mass { value: 87.0 },
                Position {
                    pos: V::new(x, -x, 2.0 * x),
                },
                Velocity {
                    vel: V::new(1.0, x * 1e4, -1.0),
                },
            ))
            .id();
        made.0.push_back(e);
    }
}

/// What a CPU system sees at the start of each step, while atoms are replaced
fn run_replacing(gpu: bool) -> Vec<Vec<(u32, V<f64>)>> {
    let mut app = SimulationBuilder::default().build();
    if gpu {
        app.add_plugins(atomecs::gpu::GpuPlugin::default());
    }
    app.insert_resource(Timestep { delta: 1e-6 });
    app.insert_resource(GravityConfiguration {
        apply_gravity: true,
    });
    app.init_resource::<Seen>();
    app.init_resource::<Made>();
    app.add_systems(
        Update,
        (
            see.before(atomecs::schedule::SimulationSet::Move),
            replace.in_set(atomecs::schedule::SimulationSet::Create),
        ),
    );
    for _ in 0..20 {
        app.update();
    }
    app.world_mut().remove_resource::<Seen>().unwrap().0
}

/// Atoms made and removed between steps reach the GPU before any CPU system looks at atoms.
#[test]
fn gpu_matches_cpu_while_replacing_atoms() {
    let (cpu, gpu) = (run_replacing(false), run_replacing(true));
    assert_eq!(cpu.len(), gpu.len());
    for (step, (c, g)) in cpu.iter().zip(&gpu).enumerate() {
        let numbers = |v: &Vec<(u32, V<f64>)>| v.iter().map(|x| x.0).collect::<Vec<_>>();
        assert_eq!(numbers(c), numbers(g), "different atoms at step {step}");
        for ((n, p), (_, q)) in c.iter().zip(g) {
            assert!(
                (p - q).amax() < 1e-9,
                "atom {} at step {}: {:?} on the CPU, {:?} on the GPU",
                n,
                step,
                p,
                q
            );
        }
    }
}

/// Final positions and velocities, by atom number, of atoms that gain and lose components while the simulation runs
fn run_changing_components(gpu: bool) -> Vec<(V<f64>, V<f64>)> {
    let mut b = SimulationBuilder::default();
    b.add_plugins(LaserPlugin::<N>);
    b.add_plugins(LaserCoolingPlugin::<Rubidium87_780D2, N>::default());
    let mut app = b.build();
    if gpu {
        app.add_plugins(atomecs::gpu::GpuPlugin::default());
    }
    app.insert_resource(Timestep { delta: 1e-6 });
    app.insert_resource(ScatteringFluctuationsOption::Off);
    app.insert_resource(EmissionForceOption::Off);
    let w = app.world_mut();
    w.spawn((
        QuadrupoleField3D::gauss_per_cm(18.2, V::z()),
        Position::default(),
    ));
    for d in [V::x(), -V::x(), V::y(), -V::y()] {
        w.spawn((
            GaussianBeam {
                intersection: V::zeros(),
                e_radius: 0.01,
                power: 0.02,
                direction: d,
                rayleigh_range: f64::INFINITY,
                ellipticity: 0.0,
            },
            CoolingLight::for_transition::<Rubidium87_780D2>(-6.0, 1),
        ));
    }
    let atoms: Vec<Entity> = (0..100u32)
        .map(|i| {
            let r = |k: u32| ((i * 7919 + k * 104729) % 1009) as f64 / 504.5 - 1.0;
            w.spawn((
                Atom,
                NewlyCreated,
                Force::default(),
                Mass { value: 87.0 },
                Position {
                    pos: V::new(r(1), r(2), r(3)) * 5e-4,
                },
                Velocity {
                    vel: V::new(r(4), r(5), r(6)),
                },
            ))
            .id()
        })
        .collect();
    for step in 0..60 {
        let w = app.world_mut();
        for (i, atom) in atoms.iter().enumerate() {
            // A species, which brings the components that it requires, and a magnetic dipole come and go.
            match step {
                10 if i % 2 == 0 => {
                    w.entity_mut(*atom).insert(Rubidium87_780D2);
                }
                20 if i % 3 == 0 => {
                    w.entity_mut(*atom).insert(MagneticDipole { mFgF: 1.0 });
                }
                30 if i % 4 == 0 => {
                    w.entity_mut(*atom).remove::<MagneticDipole>();
                }
                40 if i % 5 == 0 => {
                    w.entity_mut(*atom).remove::<Rubidium87_780D2>();
                }
                _ => {}
            }
        }
        app.update();
    }
    if gpu {
        atomecs::gpu::sync(app.world_mut());
    }
    let w = app.world_mut();
    let mut q = w.query_filtered::<(&AtomNumber, &Position, &Velocity), With<Atom>>();
    let mut v: Vec<_> = q.iter(w).map(|(n, p, v)| (n.0, p.pos, v.vel)).collect();
    v.sort_by_key(|x| x.0);
    v.into_iter().map(|(_, p, v)| (p, v)).collect()
}

/// Atoms that gain and lose components after they are made move the same way on both backends.
#[test]
fn gpu_matches_cpu_while_changing_components() {
    let (cpu, gpu) = (
        run_changing_components(false),
        run_changing_components(true),
    );
    assert_eq!(cpu.len(), gpu.len());
    let mut worst = (0.0f64, 0.0f64);
    for ((p, v), (q, u)) in cpu.iter().zip(&gpu) {
        worst.0 = worst.0.max((p - q).amax());
        worst.1 = worst.1.max((v - u).amax());
    }
    println!(
        "largest difference while changing components: {:e} m, {:e} m/s",
        worst.0, worst.1
    );
    assert!(worst.0 < 1e-8, "positions differ by {:e} m", worst.0);
    assert!(worst.1 < 1e-5, "velocities differ by {:e} m/s", worst.1);
}

/// Makes three atoms at the centre each step, moving outwards, which take the slots of atoms that left.
fn make_atoms_at_centre(mut made: Local<u32>, mut commands: Commands) {
    for _ in 0..3 {
        *made += 1;
        let a = *made as f64 * 2.399;
        commands.spawn((
            Atom,
            Force::default(),
            Mass { value: 87.0 },
            Position::default(),
            Velocity {
                vel: V::new(a.cos(), a.sin(), 0.3) * 9.71,
            },
        ));
    }
}

/// What [run_leaving_region] saw
struct LeavingRegion {
    /// The atoms left at each sync, by atom number
    left: Vec<Vec<u32>>,
    /// The atoms left at the end, by atom number, with their positions
    last: Vec<(u32, V<f64>)>,
    /// The number of atom entities after each step, before any sync
    entities_after_each_step: Vec<usize>,
}

/// Runs 200 steps in which atoms leave the simulation region and new ones are made, and looks at the atoms every
/// `steps_between_syncs` steps, after a sync on the GPU.
fn run_leaving_region(gpu: bool, steps_between_syncs: usize) -> LeavingRegion {
    use atomecs::shapes::{Cuboid, Cylinder, Sphere};
    use atomecs::sim_region::{SimulationVolume, VolumeType};
    let mut app = SimulationBuilder::default().build();
    if gpu {
        app.add_plugins(atomecs::gpu::GpuPlugin::default());
    }
    app.insert_resource(Timestep { delta: 1e-6 });
    app.add_systems(
        Update,
        make_atoms_at_centre.in_set(atomecs::schedule::SimulationSet::Create),
    );
    let w = app.world_mut();
    w.spawn((
        Position::default(),
        Sphere { radius: 1e-3 },
        SimulationVolume {
            volume_type: VolumeType::Inclusive,
        },
    ));
    w.spawn((
        Position {
            pos: V::new(3e-4, 0.0, 0.0),
        },
        Cuboid {
            half_width: V::new(1e-4, 2e-4, 3e-4),
        },
        SimulationVolume {
            volume_type: VolumeType::Exclusive,
        },
    ));
    w.spawn((
        Position {
            pos: V::new(0.0, -4e-4, 0.0),
        },
        Cylinder::new(1e-4, 4e-4, V::new(1.0, 1.0, 0.0)),
        SimulationVolume {
            volume_type: VolumeType::Exclusive,
        },
    ));
    // Atoms fly out from near the centre in all directions, at many speeds.
    for i in 0..400 {
        let (a, b) = (i as f64 * 2.399, (i % 17) as f64 / 17.0 * 2.0 - 1.0);
        let direction = V::new(
            a.cos() * (1.0 - b * b).sqrt(),
            a.sin() * (1.0 - b * b).sqrt(),
            b,
        );
        w.spawn((
            Atom,
            Force::default(),
            Mass { value: 87.0 },
            Position {
                pos: direction * 1.3e-5,
            },
            Velocity {
                // Not round numbers, so that no atom lands exactly on the edge of a volume.
                vel: direction * (1.37 + (i % 23) as f64 * 2.03),
            },
        ));
    }
    let (mut left, mut entities_after_each_step) = (vec![], vec![]);
    for step in 1..=200 {
        app.update();
        let w = app.world_mut();
        entities_after_each_step.push(w.query_filtered::<(), With<Atom>>().iter(w).count());
        if step % steps_between_syncs != 0 {
            continue;
        }
        if gpu {
            atomecs::gpu::sync(w);
        }
        let mut numbers: Vec<u32> = w
            .query_filtered::<&AtomNumber, With<Atom>>()
            .iter(w)
            .map(|n| n.0)
            .collect();
        numbers.sort();
        left.push(numbers);
    }
    let w = app.world_mut();
    let mut last: Vec<(u32, V<f64>)> = w
        .query_filtered::<(&AtomNumber, &Position), With<Atom>>()
        .iter(w)
        .map(|(n, p)| (n.0, p.pos))
        .collect();
    last.sort_by_key(|x| x.0);
    LeavingRegion {
        left,
        last,
        entities_after_each_step,
    }
}

/// Atoms leave the simulation region at the same step on both backends, and new atoms that take their slots stay.
#[test]
fn gpu_matches_cpu_while_atoms_leave_region() {
    let (cpu, gpu) = (run_leaving_region(false, 1), run_leaving_region(true, 1));
    let (cpu_left, cpu_last, gpu_left, gpu_last) = (cpu.left, cpu.last, gpu.left, gpu.last);
    let first_atoms_left = cpu_left
        .last()
        .unwrap()
        .iter()
        .filter(|&&n| n < 400)
        .count();
    assert!(first_atoms_left < 200, "most atoms leave");
    assert!(first_atoms_left > 0, "some atoms stay");
    assert!(
        cpu_left.last().unwrap().iter().any(|&n| n >= 400),
        "new atoms stay"
    );
    for (step, (c, g)) in cpu_left.iter().zip(&gpu_left).enumerate() {
        assert_eq!(c, g, "different atoms left after step {}", step);
    }
    for ((n, p), (_, q)) in cpu_last.iter().zip(&gpu_last) {
        assert!(
            (p - q).amax() < 1e-9,
            "atom {}: {:?} on the CPU, {:?} on the GPU",
            n,
            p,
            q
        );
    }
}

/// On the GPU, atoms that leave are despawned when something next looks at atoms, or every 10 steps as
/// `GpuSyncConfiguration` says by default, rather than in the step they leave. Until then kernels skip them, so the
/// same atoms are left as on the CPU.
#[test]
fn gpu_puts_off_removal_until_atoms_are_looked_at() {
    for steps_between_syncs in [25, 200] {
        let (cpu, gpu) = (
            run_leaving_region(false, steps_between_syncs),
            run_leaving_region(true, steps_between_syncs),
        );
        assert_eq!(cpu.left, gpu.left, "the same atoms are left at each look");
        for ((n, p), (_, q)) in cpu.last.iter().zip(&gpu.last) {
            assert!(
                (p - q).amax() < 1e-9,
                "atom {}: {:?} on the CPU, {:?} on the GPU",
                n,
                p,
                q
            );
        }
        // Atoms that left, and are not yet despawned on the GPU, after each step
        let waiting: Vec<usize> = gpu
            .entities_after_each_step
            .iter()
            .zip(&cpu.entities_after_each_step)
            .map(|(g, c)| g - c)
            .collect();
        assert!(
            waiting.iter().any(|&n| n > 0),
            "removal was put off: {:?}",
            waiting
        );
        // Atoms removed on the CPU in each step: 400 to begin with, and 3 made in each step.
        let removed: Vec<usize> = (0..waiting.len())
            .map(|step| {
                let before = match step {
                    0 => 400,
                    _ => cpu.entities_after_each_step[step - 1],
                };
                before + 3 - cpu.entities_after_each_step[step]
            })
            .collect();
        // The GPU despawns removed atoms at least every 10 steps: those still waiting all left in the last 10 steps.
        for (step, n) in waiting.iter().enumerate() {
            let removed_in_last_10_steps: usize =
                removed[step.saturating_sub(9)..=step].iter().sum();
            assert!(
                *n <= removed_in_last_10_steps,
                "after step {}, {} atoms wait, but only {} left in the last 10 steps: {:?}",
                step + 1,
                n,
                removed_in_last_10_steps,
                waiting
            );
        }
    }
}

/// Final positions and velocities, by atom number, of atoms in a time-orbiting potential: a quadrupole field and a
/// rotating uniform field.
fn run_top(gpu: bool, rotating: bool) -> Vec<(u32, V<f64>, V<f64>)> {
    use atomecs::magnetic::top::UniformFieldRotator;
    let mut app = SimulationBuilder::default().build();
    if gpu {
        app.add_plugins(atomecs::gpu::GpuPlugin::default());
    }
    app.insert_resource(Timestep { delta: 1e-6 });
    let w = app.world_mut();
    w.spawn((
        QuadrupoleField3D::gauss_per_cm(100.0, V::z()),
        Position::default(),
    ));
    if rotating {
        w.spawn((
            UniformMagneticField::gauss(V::zeros()),
            Position::default(),
            UniformFieldRotator {
                amplitude: 5e-4,
                frequency: 7.3e3,
            },
        ));
    }
    for i in 0..100u32 {
        let r = |k: u32| ((i * 7919 + k * 104729) % 1009) as f64 / 504.5 - 1.0;
        w.spawn((
            Atom,
            Force::default(),
            Mass { value: 87.0 },
            MagneticDipole { mFgF: 1.0 },
            Position {
                pos: V::new(r(1), r(2), r(3)) * 1e-4,
            },
            Velocity {
                vel: V::new(r(4), r(5), r(6)) * 0.1,
            },
        ));
    }
    for _ in 0..STEPS {
        app.update();
    }
    if gpu {
        atomecs::gpu::sync(app.world_mut());
    }
    let w = app.world_mut();
    let mut atoms: Vec<_> = w
        .query_filtered::<(&AtomNumber, &Position, &Velocity), With<Atom>>()
        .iter(w)
        .map(|(n, p, v)| (n.0, p.pos, v.vel))
        .collect();
    atoms.sort_by_key(|x| x.0);
    atoms
}

/// The rotating field of a TOP trap reaches the GPU each step.
#[test]
fn gpu_matches_cpu_in_top_trap() {
    let (cpu, gpu) = (run_top(false, true), run_top(true, true));
    assert_eq!(cpu.len(), gpu.len());
    let without_rotation = run_top(false, false);
    assert!(
        cpu.iter()
            .zip(&without_rotation)
            .any(|((_, p, _), (_, q, _))| (p - q).amax() > 1e-7),
        "the rotating field moves the atoms"
    );
    for ((n, p, v), (_, q, u)) in cpu.iter().zip(&gpu) {
        assert!(
            (p - q).amax() < 1e-9,
            "atom {}: {:?} on the CPU, {:?} on the GPU",
            n,
            p,
            q
        );
        assert!(
            (v - u).amax() < 1e-5,
            "atom {}: {:?} on the CPU, {:?} on the GPU",
            n,
            v,
            u
        );
    }
}

const DEPUMP_CHANCE: f64 = 5e-5;

/// For each step, the atom numbers of atoms whose transition is disabled; and at the end, whether each atom's
/// transition is enabled.
fn run_repump(gpu: bool) -> (Vec<Vec<u32>>, Vec<(u32, bool)>) {
    use atomecs::laser_cooling::repump::RepumpPlugin;
    use atomecs::laser_cooling::transition::TransitionStatus;
    let mut b = SimulationBuilder::default();
    b.add_plugins(LaserPlugin::<N>);
    b.add_plugins(LaserCoolingPlugin::<Rubidium87_780D2, N>::default());
    b.add_plugins(RepumpPlugin::<Rubidium87_780D2>::new(DEPUMP_CHANCE));
    let mut app = b.build();
    if gpu {
        app.add_plugins(atomecs::gpu::GpuPlugin::default());
    }
    app.insert_resource(Timestep { delta: 1e-6 });
    app.insert_resource(ScatteringFluctuationsOption::Off);
    app.insert_resource(EmissionForceOption::Off);
    // The same random numbers on both backends.
    app.insert_resource(atomecs::random::RandomSeed(7));
    let w = app.world_mut();
    for direction in [V::x(), -V::x(), V::y(), -V::y()] {
        w.spawn((
            GaussianBeam {
                intersection: V::zeros(),
                e_radius: 0.01,
                power: 0.01,
                direction,
                rayleigh_range: f64::INFINITY,
                ellipticity: 0.0,
            },
            CoolingLight::for_transition::<Rubidium87_780D2>(-6.0, 1),
        ));
    }
    for i in 0..200u32 {
        let r = |k: u32| ((i * 7919 + k * 104729) % 1009) as f64 / 504.5 - 1.0;
        w.spawn((
            Atom,
            Force::default(),
            Mass { value: 87.0 },
            Rubidium87_780D2,
            Position {
                pos: V::new(r(1), r(2), r(3)) * 1e-3,
            },
            Velocity {
                vel: V::new(r(4), r(5), r(6)),
            },
        ));
    }
    let mut dark = vec![];
    for _ in 0..STEPS {
        app.update();
        if gpu {
            atomecs::gpu::sync(app.world_mut());
        }
        let w = app.world_mut();
        let mut numbers: Vec<u32> = w
            .query::<(&AtomNumber, &TransitionStatus<Rubidium87_780D2>)>()
            .iter(w)
            .filter(|(_, s)| !s.enabled)
            .map(|(n, _)| n.0)
            .collect();
        numbers.sort();
        dark.push(numbers);
    }
    if gpu {
        atomecs::gpu::sync(app.world_mut());
    }
    let w = app.world_mut();
    let mut status: Vec<_> = w
        .query::<(&AtomNumber, &TransitionStatus<Rubidium87_780D2>)>()
        .iter(w)
        .map(|(n, s)| (n.0, s.enabled))
        .collect();
    status.sort_by_key(|x| x.0);
    (dark, status)
}

/// The same atoms fall into dark states at the same steps on both backends.
#[test]
fn gpu_matches_cpu_with_repump_loss() {
    let ((cpu_dark, cpu_status), (gpu_dark, gpu_status)) = (run_repump(false), run_repump(true));
    let last = cpu_dark.last().unwrap().len();
    assert!(
        last > 10 && last < 190,
        "some atoms go dark, not all: {}",
        last
    );
    for (step, (c, g)) in cpu_dark.iter().zip(&gpu_dark).enumerate() {
        assert_eq!(c, g, "different atoms dark after step {}", step);
    }
    assert_eq!(cpu_status, gpu_status);
    for (n, enabled) in &cpu_status {
        assert_eq!(!enabled, cpu_dark.last().unwrap().contains(n), "atom {}", n);
    }
}

/// Every atom's magnetic field, its Jacobian and the atom's velocity, by atom number.
type GridSamples = Vec<(u32, V<f64>, nalgebra::Matrix3<f64>, V<f64>)>;

/// Samples halfway through and at the end, with two grids: one gives the value of the cell, and the edge outside, and
/// has Jacobians, calculated from its field; the other blends values, gives nothing outside, and has no Jacobians.
/// Halfway through, the second grid changes. Atoms start at rest, and only the Jacobians give them a force.
fn run_grids(gpu: bool) -> (GridSamples, GridSamples) {
    use atomecs::field::{Interpolation, Padding};
    use atomecs::magnetic::grid::*;
    use atomecs::magnetic::MagneticFieldSampler;
    let mut app = SimulationBuilder::default().build();
    app.add_plugins(MagneticGridPlugin);
    if gpu {
        app.add_plugins(atomecs::gpu::GpuPlugin::default().read_on_cpu::<MagneticFieldSampler>());
    }
    app.insert_resource(Timestep { delta: 1e-6 });
    let grid = |cells: [i32; 3], position: V<f64>, interpolation, padding| {
        let mut values = vec![];
        for x in 0..cells[0] {
            for y in 0..cells[1] {
                for z in 0..cells[2] {
                    let (x, y, z) = (x as f64, y as f64, z as f64);
                    values.push(V::new(x + 0.3 * y * y, y - 2.0 * z, z * x + 1.0) * 1e-4);
                }
            }
        }
        PrecalculatedMagneticFieldGrid {
            extent_spatial: V::new(2e-3, 3e-3, 4e-3),
            position,
            extent_cells: V::new(cells[0], cells[1], cells[2]),
            grid: values,
            interpolation,
            jacobians: None,
            padding,
        }
    };
    let w = app.world_mut();
    let mut with_jacobians = grid(
        [4, 5, 6],
        V::zeros(),
        Interpolation::None,
        Padding::ClampToEdge,
    );
    with_jacobians.calculate_jacobians();
    w.spawn(with_jacobians);
    let blended = w
        .spawn(grid(
            [5, 3, 7],
            V::new(5e-4, 0.0, -1e-3),
            Interpolation::Trilinear,
            Padding::Zero,
        ))
        .id();
    // Inside both grids, and outside each
    for i in 0..200u32 {
        let r = |k: u32| ((i * 7919 + k * 104729) % 1009) as f64 / 504.5 - 1.0;
        w.spawn((
            Atom,
            Mass { value: 87.0 },
            MagneticDipole { mFgF: 1.0 },
            Position {
                pos: V::new(r(1) * 1.5e-3, r(2) * 2e-3, r(3) * 3e-3)
                    // Off the boundaries of cells, as atoms move, and a nanometre apart could
                    // be in different cells on the two backends
                    + V::new(1.7e-5, 2.3e-5, 3.1e-5),
            },
            Velocity { vel: V::zeros() },
            Force::default(),
        ));
    }
    let fields = |app: &mut App| {
        if gpu {
            atomecs::gpu::sync(app.world_mut());
        }
        let w = app.world_mut();
        let mut atoms: Vec<_> = w
            .query_filtered::<(&AtomNumber, &MagneticFieldSampler, &Velocity), With<Atom>>()
            .iter(w)
            .map(|(n, s, v)| (n.0, s.field, s.jacobian, v.vel))
            .collect();
        atoms.sort_by_key(|x| x.0);
        atoms
    };
    for _ in 0..5 {
        app.update();
    }
    let before = fields(&mut app);
    let mut changed = app
        .world_mut()
        .get_mut::<PrecalculatedMagneticFieldGrid>(blended)
        .unwrap();
    changed.grid.iter_mut().for_each(|b| *b *= -3.0);
    for _ in 0..5 {
        app.update();
    }
    (before, fields(&mut app))
}

/// Grids, and the Jacobians of those that have them, are sampled the same on both backends, and a grid that changes
/// reaches the GPU.
#[test]
fn gpu_matches_cpu_in_magnetic_grids() {
    let (cpu, gpu) = (run_grids(false), run_grids(true));
    for (cpu, gpu) in [(&cpu.0, &gpu.0), (&cpu.1, &gpu.1)] {
        assert_eq!(cpu.len(), gpu.len());
        // Kernels sample in `f32`.
        for ((n, b, j, v), (_, c, k, u)) in cpu.iter().zip(gpu) {
            assert!(
                (b - c).amax() <= 1e-6 * b.amax(),
                "atom {}: {:?} on the CPU, {:?} on the GPU",
                n,
                b,
                c
            );
            assert!(
                (j - k).amax() <= 1e-5 * j.amax(),
                "atom {}: Jacobian {} on the CPU, {} on the GPU",
                n,
                j,
                k
            );
            assert!(
                (v - u).amax() <= 1e-4 * v.amax() + 1e-12,
                "atom {}: velocity {:?} on the CPU, {:?} on the GPU",
                n,
                v,
                u
            );
        }
    }
    assert!(
        cpu.0
            .iter()
            .zip(&cpu.1)
            .any(|((_, b, ..), (_, c, ..))| (b - c).amax() > 1e-5),
        "the change to the grid changes the field"
    );
    assert!(
        cpu.1
            .iter()
            .all(|(_, _, j, v)| j.amax() > 0.0 && v.amax() > 0.0),
        "Jacobians give every atom a force"
    );
}
