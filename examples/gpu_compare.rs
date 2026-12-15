//! Every kind of force, without random numbers, on the CPU or (with argument `gpu`) the GPU. Prints final positions and
//! velocities exactly. A second argument gives the number of steps.
use atomecs::{
    atom::*,
    dipole::*,
    gravity::GravityConfiguration,
    initiate::NewlyCreated,
    integrator::Timestep,
    laser::{frame::Frame, gaussian::*, *},
    laser_cooling::{
        force::EmissionForceOption, photons_scattered::ScatteringFluctuationsOption, *,
    },
    magnetic::{analytic::*, force::MagneticDipole, quadrupole::*, uniform::*},
    simulation::SimulationBuilder,
    species::*,
};
use bevy::prelude::*;
use nalgebra::{Unit, Vector3 as V};
const N: usize = 9;
fn main() {
    let gpu = std::env::args().nth(1).as_deref() == Some("gpu");
    let steps: usize = std::env::args().nth(2).map_or(3000, |s| s.parse().unwrap());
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
    app.insert_resource(ScatteringFluctuationsOption::Off);
    app.insert_resource(EmissionForceOption::Off);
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
    for i in 0..500u32 {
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
    let t = std::time::Instant::now();
    for i in 0..steps {
        if i == steps / 3 {
            app.world_mut().despawn(lasers[2]);
        }
        if i == 2 * steps / 3 {
            app.world_mut().spawn((
                beam(V::y()),
                CoolingLight::for_transition::<Rubidium87_780D2>(-8.0, 1),
            ));
        }
        app.update();
    }
    if gpu {
        atomecs::gpu::sync(app.world_mut());
        let g = app.world().resource::<atomecs::gpu::Gpu>();
        eprintln!("{}: {:?}", g.name, g.counts);
        for l in &g.log {
            eprintln!("KERNEL {l}");
        }
        for l in &g.syncs {
            eprintln!("SYNC {l}");
        }
    }
    eprintln!(
        "{:.3} ms per step",
        t.elapsed().as_secs_f64() * 1e3 / steps as f64
    );
    let mut q = app.world_mut().query::<(Entity, &Position, &Velocity)>();
    let mut v: Vec<_> = q
        .iter(app.world())
        .filter(|x| app.world().get::<Atom>(x.0).is_some())
        .map(|(e, p, v)| (e, p.pos, v.vel))
        .collect();
    v.sort_by_key(|x| x.0.index());
    for (i, (_, p, v)) in v.iter().enumerate() {
        println!(
            "ATOM {i} {:e} {:e} {:e} {:e} {:e} {:e}",
            p.x, p.y, p.z, v.x, v.y, v.z
        );
    }
}
