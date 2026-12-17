//! Magnetic fields given on grids.
use crate::atom::Position;
use crate::field::Field;
#[allow(unused_imports)]
use crate::field::{Grid, GridShape, Interpolation, Padding};
use crate::magnetic::MagneticFieldSampler;
use crate::per_atom::per_atom;
#[allow(unused_imports)]
use crate::real::{self, Vector3, *};

cpu! {
    use bevy::prelude::*;
    use serde::{Deserialize, Serialize};

    /// Defines a magnetic field using a grid-based representation. Needs a `MagneticGridPlugin`. The fields of all
    /// grids are added together, and so are their Jacobians.
    ///
    /// The grid is ordered as a linear array, with elements ordered in priority z,y,x;
    /// items with dz=1 are adjacent in memory. Each value is the field at the centre of its cell.
    ///
    /// Grids are checked when they are deserialized, from any format: see [PrecalculatedMagneticFieldGrid::check].
    ///
    /// # Fields
    ///
    /// `extent_spatial`: Size of the grid, in units of m.
    ///
    /// `position`: Position of the grid center, in units of m.
    ///
    /// `extent_cells`: Size of the grid in cells, along the (x,y,z) axes.
    ///
    /// `grid`: `Vec<Vector3<f64>>` containing the field at each grid cell, in units of T.
    ///
    /// `jacobians`: optionally, the Jacobian of the field at each cell, in units of T/m, in the same order. Column `j`
    /// is the derivative of the field along axis `j`, so element `(i, j)` is dB_i/dx_j. In a file, each is 9 numbers,
    /// by column: dBx/dx, dBy/dx, dBz/dx, dBx/dy, and so on. Without them, the grid adds nothing to the Jacobian, so
    /// atoms feel no magnetic dipole force from it. A file may instead say `"calculate_jacobians": true`, to find them
    /// from the field with [PrecalculatedMagneticFieldGrid::calculate_jacobians].
    ///
    /// `interpolation`: how the field between the centres of cells is found. By default, it is that of the cell.
    ///
    /// `padding`: what the field is outside the grid. By default, it is that at the nearest edge. The Jacobian is
    /// sampled in the same way.
    #[derive(Serialize, Deserialize, Component, Clone, Debug)]
    #[serde(try_from = "PrecalculatedMagneticFieldGridFile")]
    pub struct PrecalculatedMagneticFieldGrid {
        pub extent_spatial: Vector3,
        pub position: Vector3,
        pub extent_cells: nalgebra::Vector3<i32>,
        pub grid: Vec<Vector3>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub jacobians: Option<Vec<Matrix3>>,
        pub interpolation: Interpolation,
        pub padding: Padding,
    }

    /// A [PrecalculatedMagneticFieldGrid] as written in a file
    #[derive(Deserialize)]
    struct PrecalculatedMagneticFieldGridFile {
        extent_spatial: Vector3,
        position: Vector3,
        extent_cells: nalgebra::Vector3<i32>,
        grid: Vec<Vector3>,
        #[serde(default)]
        jacobians: Option<Vec<Matrix3>>,
        /// Finds the Jacobians from the field, with [PrecalculatedMagneticFieldGrid::calculate_jacobians]
        #[serde(default)]
        calculate_jacobians: bool,
        #[serde(default)]
        interpolation: Interpolation,
        #[serde(default)]
        padding: Padding,
    }

    impl TryFrom<PrecalculatedMagneticFieldGridFile> for PrecalculatedMagneticFieldGrid {
        type Error = String;
        fn try_from(file: PrecalculatedMagneticFieldGridFile) -> Result<Self, String> {
            if file.calculate_jacobians && file.jacobians.is_some() {
                return Err("a magnetic grid gives `jacobians` and also asks to `calculate_jacobians`".into());
            }
            let mut grid = PrecalculatedMagneticFieldGrid {
                extent_spatial: file.extent_spatial,
                position: file.position,
                extent_cells: file.extent_cells,
                grid: file.grid,
                jacobians: file.jacobians,
                interpolation: file.interpolation,
                padding: file.padding,
            };
            grid.check()?;
            if file.calculate_jacobians {
                grid.calculate_jacobians();
            }
            Ok(grid)
        }
    }

    impl PrecalculatedMagneticFieldGrid {
        /// Checks that the grid makes sense: at least one cell along each axis, a size above zero, a value for each
        /// cell (and a Jacobian, if there are any), and only finite numbers.
        pub fn check(&self) -> Result<(), String> {
            if self.extent_cells.iter().any(|n| *n < 1) {
                return Err(format!(
                    "a magnetic grid needs at least one cell along each axis, but has {:?}",
                    self.extent_cells.as_slice()
                ));
            }
            if self.extent_spatial.iter().any(|x| !x.is_finite() || *x <= 0.0) {
                return Err(format!(
                    "a magnetic grid needs a finite size above zero along each axis, but has {:?}",
                    self.extent_spatial.as_slice()
                ));
            }
            if self.position.iter().any(|x| !x.is_finite()) {
                return Err(format!("a magnetic grid is at {:?}", self.position.as_slice()));
            }
            let cells: usize = self.extent_cells.iter().map(|n| *n as usize).product();
            let count = |name: &str, n: usize| match n == cells {
                true => Ok(()),
                false => Err(format!(
                    "a magnetic grid of {:?} cells needs {} values in `{}`, but has {}",
                    self.extent_cells.as_slice(),
                    cells,
                    name,
                    n
                )),
            };
            count("grid", self.grid.len())?;
            if let Some(i) = self.grid.iter().position(|b| b.iter().any(|x| !x.is_finite())) {
                return Err(format!("the field of a magnetic grid at cell {} is {:?}", i, self.grid[i].as_slice()));
            }
            if let Some(jacobians) = &self.jacobians {
                count("jacobians", jacobians.len())?;
                if let Some(i) = jacobians.iter().position(|j| j.iter().any(|x| !x.is_finite())) {
                    return Err(format!(
                        "the Jacobian of a magnetic grid at cell {} is {:?}",
                        i,
                        jacobians[i].as_slice()
                    ));
                }
            }
            Ok(())
        }

        /// Sets the Jacobians from the field, by central differences between neighbouring cells, or one-sided ones at
        /// the edges of the grid. Along an axis of one cell, the field does not change.
        pub fn calculate_jacobians(&mut self) {
            let n = self.extent_cells.map(|n| n as usize);
            let step = self.extent_spatial.component_div(&n.cast::<f64>());
            let at = |c: [usize; 3]| self.grid[(c[0] * n[1] + c[1]) * n[2] + c[2]];
            let mut jacobians = Vec::with_capacity(self.grid.len());
            for x in 0..n[0] {
                for y in 0..n[1] {
                    for z in 0..n[2] {
                        let c = [x, y, z];
                        let derivative = |axis: usize| {
                            if n[axis] == 1 {
                                return Vector3::zeros();
                            }
                            let (mut below, mut above) = (c, c);
                            below[axis] = c[axis].saturating_sub(1);
                            above[axis] = (c[axis] + 1).min(n[axis] - 1);
                            let apart = (above[axis] - below[axis]) as f64 * step[axis];
                            (at(above) - at(below)) / apart
                        };
                        jacobians.push(Matrix3::from_columns(&[derivative(0), derivative(1), derivative(2)]));
                    }
                }
            }
            self.jacobians = Some(jacobians);
        }

        pub fn position_to_grid_index(&self, pos: &Vector3) -> i32 {
            let delta = pos - (self.position - self.extent_spatial / 2.0);
            let fraction = delta.component_div(&self.extent_spatial);
            // calculate cell ids
            let cell_id = nalgebra::Vector3::new(
                ((fraction[0] * self.extent_cells[0] as f64) as i32)
                    .max(0)
                    .min(self.extent_cells[0] - 1),
                ((fraction[1] * self.extent_cells[1] as f64) as i32)
                    .max(0)
                    .min(self.extent_cells[1] - 1),
                ((fraction[2] * self.extent_cells[2] as f64) as i32)
                    .max(0)
                    .min(self.extent_cells[2] - 1),
            );
            self.extent_cells[2] * (self.extent_cells[1] * cell_id[0] + cell_id[1]) + cell_id[2]
        }

        /// Where the grid is and how it is sampled
        pub fn shape(&self) -> GridShape {
            let cells = |i: usize| {
                assert!(self.extent_cells[i] > 0, "a grid needs at least one cell along each axis");
                self.extent_cells[i] as u32
            };
            GridShape {
                corner: self.position - self.extent_spatial / 2.0,
                size: self.extent_spatial,
                cells: [cells(0), cells(1), cells(2)],
                interpolation: self.interpolation,
                padding: self.padding,
            }
        }

        /// The field of this grid at `pos`, as its [interpolation](Interpolation) and [padding](Padding) say
        pub fn get_field(&self, pos: &Vector3) -> Vector3 {
            self.shape().sample(*pos, |i| self.grid[i])
        }

        /// The Jacobian of the field of this grid at `pos`, sampled as the field is, or zero without Jacobians
        pub fn get_jacobian(&self, pos: &Vector3) -> Matrix3 {
            match &self.jacobians {
                Some(j) => self.shape().sample(*pos, |i| j[i]),
                None => Matrix3::zeros(),
            }
        }
    }

    /// The magnetic field of [PrecalculatedMagneticFieldGrid]s
    impl Grid for PrecalculatedMagneticFieldGrid {
        type Component = Self;
        type Value = Vector3;
        const UNIT: f64 = real::gpu_unit::TESLA;
        fn shape(grid: &Self) -> GridShape {
            grid.shape()
        }
        fn values(grid: &Self) -> Option<&[Vector3]> {
            Some(&grid.grid)
        }
    }

    /// The Jacobians of the magnetic field of [PrecalculatedMagneticFieldGrid]s, for those that have them
    pub struct PrecalculatedMagneticGridJacobian;
    impl Grid for PrecalculatedMagneticGridJacobian {
        type Component = PrecalculatedMagneticFieldGrid;
        type Value = Matrix3;
        const UNIT: f64 = real::gpu_unit::TESLA / real::gpu_unit::METRE;
        fn shape(grid: &PrecalculatedMagneticFieldGrid) -> GridShape {
            grid.shape()
        }
        fn values(grid: &PrecalculatedMagneticFieldGrid) -> Option<&[Matrix3]> {
            grid.jacobians.as_deref()
        }
    }
}

/// On the GPU, only the type of its values
#[cfg(target_arch = "spirv")]
pub struct PrecalculatedMagneticFieldGrid;
#[cfg(target_arch = "spirv")]
impl Grid for PrecalculatedMagneticFieldGrid {
    type Value = Vector3;
}
/// On the GPU, only the type of its values
#[cfg(target_arch = "spirv")]
pub struct PrecalculatedMagneticGridJacobian;
#[cfg(target_arch = "spirv")]
impl Grid for PrecalculatedMagneticGridJacobian {
    type Value = Matrix3;
}

/// Adds the fields of all [PrecalculatedMagneticFieldGrid]s to the [MagneticFieldSampler], and the Jacobians of those
/// that have them.
#[per_atom]
pub fn sample_magnetic_grids(
    fields: &Field<PrecalculatedMagneticFieldGrid>,
    jacobians: &Field<PrecalculatedMagneticGridJacobian>,
    position: &Position,
    sampler: &mut MagneticFieldSampler,
) {
    sampler.field += fields.sample(position.pos);
    // Most grids have no Jacobians: adding zero would still write every atom's.
    if !jacobians.is_empty() {
        sampler.jacobian += jacobians.sample(position.pos);
    }
}
