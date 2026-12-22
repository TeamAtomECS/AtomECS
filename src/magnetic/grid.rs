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
            jacobians: None,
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
        let field = Field::<PrecalculatedMagneticFieldGrid>::new(&grids);
        for p in positions() {
            assert_eq!(field.sample(p), a.get_field(&p) + b.get_field(&p));
        }
    }

    /// The Jacobian of `linear`, column by column: the derivative along each axis
    fn linear_jacobian() -> nalgebra::Matrix3<f64> {
        nalgebra::Matrix3::from_columns(&[
            Vector3::new(2.0, 0.0, 1.0),
            Vector3::new(-1.0, 0.0, 1.0),
            Vector3::new(0.0, 3.0, 1.0),
        ])
    }

    #[test]
    fn calculated_jacobians_of_linear_field_are_exact() {
        let mut g = grid(linear);
        g.calculate_jacobians();
        let jacobians = g.jacobians.as_ref().unwrap();
        assert_eq!(jacobians.len(), g.grid.len());
        for j in jacobians {
            assert!((j - linear_jacobian()).amax() < 1e-12, "{}", j);
        }
        // Sampled anywhere, inside or out, as the edges are clamped
        g.interpolation = Interpolation::Trilinear;
        for p in positions() {
            assert!((g.get_jacobian(&p) - linear_jacobian()).amax() < 1e-12);
        }
    }

    #[test]
    fn field_adds_jacobians_of_grids_that_have_them() {
        let (mut a, b) = (grid(linear), grid(linear));
        a.calculate_jacobians();
        let grids = [&a, &b];
        let field = Field::<PrecalculatedMagneticGridJacobian>::new(&grids);
        for p in positions().take(10) {
            assert!((field.sample(p) - linear_jacobian()).amax() < 1e-12);
        }
    }

    /// A grid in JSON, with these extra fields, and `grid` replaced if given
    fn json(extra: &str, grid: Option<&str>) -> String {
        let g = grid.unwrap_or("[[1,0,0],[2,0,0],[3,0,0],[4,0,0],[5,0,0],[6,0,0]]");
        format!(
            r#"{{"extent_spatial":[3,2,1],"position":[0,0,0],"extent_cells":[3,2,1],"grid":{g}{extra}}}"#
        )
    }
    fn load(text: &str) -> Result<PrecalculatedMagneticFieldGrid, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }

    #[test]
    fn loads_files_without_new_fields() {
        let g = load(&json("", None)).unwrap();
        assert!(g.jacobians.is_none());
        assert_eq!(g.interpolation, Interpolation::None);
        assert_eq!(g.padding, Padding::ClampToEdge);
    }

    #[test]
    fn loads_or_calculates_jacobians() {
        let nine = "[1,2,3,4,5,6,7,8,9]";
        let given = load(&json(
            &format!(r#","jacobians":[{}]"#, [nine; 6].join(",")),
            None,
        ))
        .unwrap();
        // By column
        assert_eq!(given.jacobians.unwrap()[0][(0, 1)], 4.0);
        let calculated = load(&json(r#","calculate_jacobians":true"#, None)).unwrap();
        // Cells are 1 m, and Bx = 1 + 2x + y, in cells: one-sided differences at the corner
        let j = calculated.jacobians.unwrap();
        assert_eq!(j[0].column(0), Vector3::new(2.0, 0.0, 0.0));
        assert_eq!(j[0].column(1), Vector3::new(1.0, 0.0, 0.0));
        assert_eq!(j[0].column(2), Vector3::zeros());
    }

    #[test]
    fn saved_grids_load_the_same() {
        let mut g = grid(linear);
        g.calculate_jacobians();
        g.interpolation = Interpolation::Trilinear;
        let loaded = load(&serde_json::to_string(&g).unwrap()).unwrap();
        assert_eq!(loaded.grid, g.grid);
        assert_eq!(loaded.jacobians, g.jacobians);
        assert_eq!(loaded.interpolation, g.interpolation);
    }

    #[test]
    fn rejects_bad_grids() {
        let nine = "[1,2,3,4,5,6,7,8,9]";
        for (file, says) in [
            (
                json("", Some("[[1,0,0]]")),
                "needs 6 values in `grid`, but has 1",
            ),
            (
                json(&format!(r#","jacobians":[{nine}]"#), None),
                "needs 6 values in `jacobians`, but has 1",
            ),
            (
                json(
                    &format!(
                        r#","jacobians":[{}],"calculate_jacobians":true"#,
                        [nine; 6].join(",")
                    ),
                    None,
                ),
                "also asks to `calculate_jacobians`",
            ),
            (
                json("", None).replace("[3,2,1],\"grid", "[3,0,1],\"grid"),
                "at least one cell",
            ),
            (
                json("", None).replace("[3,2,1],\"position", "[3,-2,1],\"position"),
                "size above zero",
            ),
        ] {
            let error = load(&file).unwrap_err();
            assert!(
                error.contains(says),
                "{} gives {}, not {}",
                file,
                error,
                says
            );
        }
        // JSON has no infinity, but other formats, and grids made in code, may.
        let mut g = grid(linear);
        g.grid[7].y = f64::NAN;
        assert!(g.check().unwrap_err().contains("at cell 7"));
        g.grid[7].y = 0.0;
        g.calculate_jacobians();
        g.jacobians.as_mut().unwrap()[3][(1, 2)] = f64::INFINITY;
        assert!(g
            .check()
            .unwrap_err()
            .contains("Jacobian of a magnetic grid at cell 3"));
    }
}
