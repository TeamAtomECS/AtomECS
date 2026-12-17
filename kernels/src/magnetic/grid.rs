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
    /// grids are added together.
    ///
    /// The grid is ordered as a linear array, with elements ordered in priority z,y,x;
    /// items with dz=1 are adjacent in memory. Each value is the field at the centre of its cell.
    ///
    /// Grids do not contribute to the gradient of the field, so atoms feel no magnetic dipole force from them.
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
    /// `interpolation`: how the field between the centres of cells is found. By default, it is that of the cell.
    ///
    /// `padding`: what the field is outside the grid. By default, it is that at the nearest edge.
    #[derive(Serialize, Deserialize, Component)]
    pub struct PrecalculatedMagneticFieldGrid {
        pub extent_spatial: Vector3,
        pub position: Vector3,
        pub extent_cells: nalgebra::Vector3<i32>,
        pub grid: Vec<Vector3>,
        #[serde(default)]
        pub interpolation: Interpolation,
        #[serde(default)]
        pub padding: Padding,
    }

    impl PrecalculatedMagneticFieldGrid {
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

        /// The field of this grid at `pos`, as its [interpolation](Interpolation) and [padding](Padding) say
        pub fn get_field(&self, pos: &Vector3) -> Vector3 {
            self.shape().sample(*pos, |i| self.grid[i])
        }
    }

    impl Grid for PrecalculatedMagneticFieldGrid {
        type Value = Vector3;
        const UNIT: f64 = real::gpu_unit::TESLA;
        fn shape(&self) -> GridShape {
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
        fn values(&self) -> &[Vector3] {
            &self.grid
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

/// Adds the fields of all [PrecalculatedMagneticFieldGrid]s to the [MagneticFieldSampler].
#[per_atom]
pub fn sample_magnetic_grids(
    grids: &Field<PrecalculatedMagneticFieldGrid>,
    position: &Position,
    sampler: &mut MagneticFieldSampler,
) {
    sampler.field += grids.sample(position.pos);
}
