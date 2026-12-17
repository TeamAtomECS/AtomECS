//! Define magnetic fields using grids.
use crate::magnetic::{
    analytic, uniform::UniformMagneticField, MagneticSystemsSet, MagneticsPlugin, NO_STEP,
};
use bevy::prelude::*;

/// Adds the fields of [PrecalculatedMagneticFieldGrid]s to the
/// [MagneticFieldSampler](crate::magnetic::MagneticFieldSampler), on the CPU or the GPU. Add it after
/// [MagneticsPlugin].
pub struct MagneticGridPlugin;
impl Plugin for MagneticGridPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<MagneticsPlugin>() {
            panic!("This plugin requires a MagneticsPlugin to be added to the app first.");
        }
        app.add_systems(
            Update,
            sample_magnetic_grids
                // Otherwise it would visit every atom to add nothing.
                .run_if(any_with_component::<PrecalculatedMagneticFieldGrid>)
                .in_set(MagneticSystemsSet::SampleFields)
                .in_set(MagneticSystemsSet::Set)
                // After the analytic fields, so that rounding is reproducible.
                .after(analytic::calculate_field_contributions::<UniformMagneticField, NO_STEP>),
        );
    }
}

pub use atomecs_kernels::magnetic::grid::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::{Field, Interpolation, Padding};
    use nalgebra::Vector3;

    /// A grid of 4 x 5 x 6 cells, 1 m each, centred on the origin, whose values are `field` at the centre of each
    /// cell.
    fn grid(field: impl Fn(Vector3<f64>) -> Vector3<f64>) -> PrecalculatedMagneticFieldGrid {
        let cells = Vector3::new(4, 5, 6);
        let corner = -cells.cast::<f64>() / 2.0;
        let mut values = vec![];
        for x in 0..cells[0] {
            for y in 0..cells[1] {
                for z in 0..cells[2] {
                    let centre =
                        corner + Vector3::new(x as f64, y as f64, z as f64).add_scalar(0.5);
                    values.push(field(centre));
                }
            }
        }
        PrecalculatedMagneticFieldGrid {
            extent_spatial: cells.cast(),
            position: Vector3::zeros(),
            extent_cells: cells,
            grid: values,
            interpolation: Interpolation::None,
            padding: Padding::ClampToEdge,
        }
    }

    fn linear(p: Vector3<f64>) -> Vector3<f64> {
        Vector3::new(2.0 * p.x - p.y + 0.5, 3.0 * p.z, p.x + p.y + p.z)
    }

    /// Positions inside the grid and outside it, on every side
    fn positions() -> impl Iterator<Item = Vector3<f64>> {
        (0..1000u32).map(|i| {
            let r = |k: u32| ((i * 7919 + k * 104729) % 1009) as f64 / 504.5 - 1.0;
            Vector3::new(r(1) * 3.0, r(2) * 4.0, r(3) * 5.0)
        })
    }

    fn inside(p: &Vector3<f64>, half: Vector3<f64>) -> bool {
        p.iter().zip(half.iter()).all(|(x, h)| x.abs() <= *h)
    }

    #[test]
    fn nearest_cell_matches_old_lookup() {
        let g = grid(linear);
        for p in positions() {
            assert_eq!(
                g.get_field(&p),
                g.grid[g.position_to_grid_index(&p) as usize],
                "at {}",
                p
            );
        }
    }

    #[test]
    fn trilinear_gives_linear_field_between_centres() {
        let mut g = grid(linear);
        g.interpolation = Interpolation::Trilinear;
        // Between the first and last centres along each axis
        let centres = Vector3::new(1.5, 2.0, 2.5);
        let mut tested = 0;
        for p in positions().filter(|p| inside(p, centres)) {
            assert!((g.get_field(&p) - linear(p)).amax() < 1e-12, "at {}", p);
            tested += 1;
        }
        assert!(tested > 50);
    }

    #[test]
    fn clamp_to_edge_gives_value_at_edge() {
        for interpolation in [Interpolation::None, Interpolation::Trilinear] {
            let mut g = grid(linear);
            g.interpolation = interpolation;
            let half = Vector3::new(2.0, 2.5, 3.0);
            for p in positions().filter(|p| !inside(p, half)) {
                let edge = p.zip_map(&half, |x, h| x.clamp(-h, h));
                assert!(
                    (g.get_field(&p) - g.get_field(&edge)).amax() < 1e-12,
                    "at {}",
                    p
                );
            }
        }
    }

    #[test]
    fn zero_padding_gives_zero_outside() {
        for interpolation in [Interpolation::None, Interpolation::Trilinear] {
            let mut g = grid(linear);
            g.interpolation = interpolation;
            let clamped: Vec<_> = positions().map(|p| g.get_field(&p)).collect();
            g.padding = Padding::Zero;
            let half = Vector3::new(2.0, 2.5, 3.0);
            for (p, c) in positions().zip(clamped) {
                let expected = if inside(&p, half) {
                    c
                } else {
                    Vector3::zeros()
                };
                assert_eq!(g.get_field(&p), expected, "at {}", p);
            }
        }
    }

    #[test]
    fn field_adds_grids() {
        let (a, mut b) = (grid(linear), grid(|p| Vector3::new(1.0, -2.0, p.x)));
        b.interpolation = Interpolation::Trilinear;
        let grids = [&a, &b];
        let field = Field::new(&grids);
        for p in positions() {
            assert_eq!(field.sample(p), a.get_field(&p) + b.get_field(&p));
        }
    }
}
