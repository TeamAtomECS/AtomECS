//! Fields: values given on grids over space, which `#[per_atom]` functions sample at each atom's position.
//!
//! A grid is a component of an entity that is not an atom, such as
//! [PrecalculatedMagneticFieldGrid](crate::magnetic::grid::PrecalculatedMagneticFieldGrid). Each kind of value that
//! grids hold is a type that implements [Grid]: the magnetic field is `PrecalculatedMagneticFieldGrid` itself, and its
//! Jacobian [PrecalculatedMagneticGridJacobian](crate::magnetic::grid::PrecalculatedMagneticGridJacobian). A
//! `#[per_atom]` function takes all grids of one kind as an argument `grids: &Field<MyGrid>`, and calls
//! [Field::sample]. A function may take several fields.
//!
//! ```ignore
//! #[per_atom]
//! fn sample_magnetic_grids(
//!     fields: &Field<PrecalculatedMagneticFieldGrid>,
//!     jacobians: &Field<PrecalculatedMagneticGridJacobian>,
//!     position: &Position,
//!     sampler: &mut MagneticFieldSampler,
//! ) {
//!     sampler.field += fields.sample(position.pos);
//!     sampler.jacobian += jacobians.sample(position.pos);
//! }
//! ```
//!
//! Each grid has its own [Interpolation] and [Padding]. Fields add up the values of all their grids, as magnetic
//! fields do.
//!
//! Both backends run the same code to sample a grid, [GridShape::sample]. On the GPU, the grids of a type are kept in
//! one buffer, in `f32` and the units of kernels, and only sent again when a grid is added, changed or removed.
#[allow(unused_imports)]
use crate::real::*;
use crate::real::{Matrix3, Real, Vector3};

cpu! {
    use serde::{Deserialize, Serialize};
}

/// How a grid gives values between the centres of its cells
#[cfg_attr(not(target_arch = "spirv"), derive(Serialize, Deserialize, Debug))]
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Interpolation {
    /// The value of the cell that holds the position
    #[default]
    None,
    /// Blends the values of the 8 cells whose centres are nearest, each in proportion to how near it is
    Trilinear,
}

/// What a grid gives outside itself
#[cfg_attr(not(target_arch = "spirv"), derive(Serialize, Deserialize, Debug))]
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Padding {
    /// The value at the nearest edge of the grid. Suits fields that do not end at the grid, such as those of coils.
    #[default]
    ClampToEdge,
    /// Zero
    Zero,
}

/// Where a grid is, and how it is sampled. Each value belongs to the centre of a cell.
#[derive(Clone, Copy)]
pub struct GridShape {
    /// The corner of the grid with the lowest coordinates
    pub corner: Vector3,
    /// The size of the grid along x, y and z
    pub size: Vector3,
    /// The number of cells along x, y and z
    pub cells: [u32; 3],
    pub interpolation: Interpolation,
    pub padding: Padding,
    /// Cells per unit of length along x, y and z, so that sampling multiplies rather than divides. Made by
    /// [GridShape::new].
    pub cells_per_length: Vector3,
}

/// A value that grids can hold: one that can be blended with others.
pub trait FieldValue: Copy {
    fn zero() -> Self;
    fn plus(self, other: Self) -> Self;
    fn times(self, factor: Real) -> Self;
    /// Writes the value into a buffer for kernels. `unit` is the size of its SI unit in kernel units.
    #[cfg(not(target_arch = "spirv"))]
    fn put(&self, unit: f64, out: &mut Vec<u8>);
    /// The number of 32-bit words that [FieldValue::read] reads
    #[cfg(target_arch = "spirv")]
    const WORDS: usize;
    /// Reads the value from a buffer, at word `at`. `word` gives the word at an index.
    #[cfg(target_arch = "spirv")]
    fn read(word: impl Fn(usize) -> u32, at: usize) -> Self;
}

impl FieldValue for Vector3 {
    #[inline(always)]
    fn zero() -> Self {
        Vector3::zeros()
    }
    #[inline(always)]
    fn plus(self, other: Self) -> Self {
        self + other
    }
    #[inline(always)]
    fn times(self, factor: Real) -> Self {
        self * factor
    }
    #[cfg(not(target_arch = "spirv"))]
    fn put(&self, unit: f64, out: &mut Vec<u8>) {
        crate::gpu_data::Leaf::put(self, unit, None, out)
    }
    #[cfg(target_arch = "spirv")]
    const WORDS: usize = 3;
    #[cfg(target_arch = "spirv")]
    #[inline(always)]
    fn read(word: impl Fn(usize) -> u32, at: usize) -> Self {
        Vector3::new(
            f32::from_bits(word(at)),
            f32::from_bits(word(at + 1)),
            f32::from_bits(word(at + 2)),
        )
    }
}

impl FieldValue for Matrix3 {
    #[inline(always)]
    fn zero() -> Self {
        Matrix3::zeros()
    }
    #[inline(always)]
    fn plus(self, other: Self) -> Self {
        self + other
    }
    #[inline(always)]
    fn times(self, factor: Real) -> Self {
        self * factor
    }
    /// By column, as in kernels
    #[cfg(not(target_arch = "spirv"))]
    fn put(&self, unit: f64, out: &mut Vec<u8>) {
        crate::gpu_data::Leaf::put(self, unit, None, out)
    }
    #[cfg(target_arch = "spirv")]
    const WORDS: usize = 9;
    #[cfg(target_arch = "spirv")]
    #[inline(always)]
    fn read(word: impl Fn(usize) -> u32, at: usize) -> Self {
        let mut m = Matrix3::zeros();
        m.set_column(0, &Vector3::read(&word, at));
        m.set_column(1, &Vector3::read(&word, at + 3));
        m.set_column(2, &Vector3::read(&word, at + 6));
        m
    }
}

/// The position along one axis, in cells from the lowest corner. Turning it into an integer is safe for positions
/// within 2^31 cells of the grid.
#[inline(always)]
fn in_cells(position: Real, corner: Real, cells_per_length: Real) -> Real {
    (position - corner) * cells_per_length
}

/// The cell at `u` cells from the lowest corner, or the nearest one inside the grid.
#[inline(always)]
fn nearest_cell(u: Real, cells: u32) -> u32 {
    // Truncation, as `u` is at least -1: below 0, it is the first cell either way.
    let below = u as i32;
    if below < 0 {
        0
    } else if below as u32 >= cells {
        cells - 1
    } else {
        below as u32
    }
}

/// The whole number at or below `x`, for `x` of a size that fits in an `i32`. Truncation is one instruction, where
/// `floor` may call a function on the CPU.
#[inline(always)]
fn floor(x: Real) -> Real {
    let truncated = x as i32 as Real;
    if truncated > x {
        truncated - 1.0
    } else {
        truncated
    }
}

/// The two cells whose centres are either side of `u`, and the weight of the upper one
#[inline(always)]
fn cells_either_side(u: Real, cells: u32) -> (u32, u32, Real) {
    let from_first_centre = u - 0.5;
    let below = floor(from_first_centre);
    let weight = from_first_centre - below;
    (
        nearest_cell(below + 0.5, cells),
        nearest_cell(below + 1.5, cells),
        weight,
    )
}

impl GridShape {
    #[inline(always)]
    pub fn new(
        corner: Vector3,
        size: Vector3,
        cells: [u32; 3],
        interpolation: Interpolation,
        padding: Padding,
    ) -> Self {
        GridShape {
            corner,
            size,
            cells,
            interpolation,
            padding,
            cells_per_length: Vector3::new(
                cells[0] as Real / size.x,
                cells[1] as Real / size.y,
                cells[2] as Real / size.z,
            ),
        }
    }

    /// Where the value of a cell is kept: cells are ordered by x, then y, then z, so that z varies fastest.
    #[inline(always)]
    pub fn index(&self, x: u32, y: u32, z: u32) -> usize {
        ((x * self.cells[1] + y) * self.cells[2] + z) as usize
    }

    /// The value at `position`. `value` gives the value of the cell at an [index](GridShape::index).
    #[inline(always)]
    pub fn sample<V: FieldValue>(&self, position: Vector3, value: impl Fn(usize) -> V) -> V {
        let u = [
            in_cells(position.x, self.corner.x, self.cells_per_length.x),
            in_cells(position.y, self.corner.y, self.cells_per_length.y),
            in_cells(position.z, self.corner.z, self.cells_per_length.z),
        ];
        let outside = |u: Real, cells: u32| u < 0.0 || u > cells as Real;
        if self.padding == Padding::Zero
            && (outside(u[0], self.cells[0])
                || outside(u[1], self.cells[1])
                || outside(u[2], self.cells[2]))
        {
            return V::zero();
        }
        match self.interpolation {
            Interpolation::None => value(self.index(
                nearest_cell(u[0], self.cells[0]),
                nearest_cell(u[1], self.cells[1]),
                nearest_cell(u[2], self.cells[2]),
            )),
            Interpolation::Trilinear => {
                let (x0, x1, wx) = cells_either_side(u[0], self.cells[0]);
                let (y0, y1, wy) = cells_either_side(u[1], self.cells[1]);
                let (z0, z1, wz) = cells_either_side(u[2], self.cells[2]);
                let mut total = V::zero();
                let mut corner = 0u32;
                while corner < 8 {
                    let (x, fx) = if corner & 1 == 0 {
                        (x0, 1.0 - wx)
                    } else {
                        (x1, wx)
                    };
                    let (y, fy) = if corner & 2 == 0 {
                        (y0, 1.0 - wy)
                    } else {
                        (y1, wy)
                    };
                    let (z, fz) = if corner & 4 == 0 {
                        (z0, 1.0 - wz)
                    } else {
                        (z1, wz)
                    };
                    total = total.plus(value(self.index(x, y, z)).times(fx * fy * fz));
                    corner += 1;
                }
                total
            }
        }
    }
}

/// Words in the header of each grid in the buffer of a field: corner (3), size (3), cells (3), interpolation, padding,
/// and the word at which its values start.
const HEADER_WORDS: usize = 12;

cpu! {
    /// One set of values on grids, which a [Field] samples: those of a component, such as the magnetic field of a
    /// [PrecalculatedMagneticFieldGrid](crate::magnetic::grid::PrecalculatedMagneticFieldGrid). A component may
    /// give several, each its own type, such as the field and its Jacobian.
    pub trait Grid: Send + Sync + 'static {
        /// The component of the entities that hold the grids
        type Component: bevy::prelude::Component;
        type Value: FieldValue;
        /// The SI unit of the values, in the units of kernels: one of [crate::real::gpu_unit]
        const UNIT: f64;
        /// Where the grid is and how it is sampled, in SI units
        fn shape(grid: &Self::Component) -> GridShape;
        /// The value of each cell, at its [index](GridShape::index), or `None` if this grid has none, in which case
        /// it is left out.
        fn values(grid: &Self::Component) -> Option<&[Self::Value]>;
    }

    /// The shape and values of each grid of `T` that has values. Panics if a grid has the wrong number of values,
    /// rather than read past them.
    fn grids_with_values<'a, T: Grid>(
        grids: &[&'a T::Component],
    ) -> Vec<(GridShape, &'a [T::Value])> {
        grids.iter().filter_map(|g| {
            let (shape, values) = (T::shape(g), T::values(g)?);
            let cells = shape.cells.iter().map(|n| *n as usize).product::<usize>();
            assert!(
                values.len() == cells,
                "a grid of `{}` has {} values, but {} cells",
                std::any::type_name::<T>(),
                values.len(),
                cells
            );
            Some((shape, values))
        }).collect()
    }

    /// All grids of `T`, which a `#[per_atom]` function samples. See [crate::field].
    pub struct Field<'a, T: Grid> {
        /// Each grid's shape, made once rather than for every atom, and its values
        grids: Vec<(GridShape, &'a [T::Value])>,
    }
    impl<'a, T: Grid> Field<'a, T> {
        #[inline]
        pub fn new(grids: &[&'a T::Component]) -> Self {
            Field {
                grids: grids_with_values::<T>(grids),
            }
        }
        /// Whether there are no grids with values
        #[inline]
        pub fn is_empty(&self) -> bool {
            self.grids.is_empty()
        }
        /// The sum of the values of every grid at `position`
        #[inline]
        pub fn sample(&self, position: impl Into<Vector3>) -> T::Value {
            let position = position.into();
            let mut total = T::Value::zero();
            for (shape, values) in &self.grids {
                total = total.plus(shape.sample(position, |i| values[i]));
            }
            total
        }
    }

    /// The buffer of a field for kernels: the number of grids, a header for each, then their values, in the units of
    /// kernels.
    pub fn gpu_bytes<T: Grid>(grids: &[&T::Component]) -> Vec<u8> {
        use crate::real::gpu_unit::METRE;
        let grids = grids_with_values::<T>(grids);
        let mut values = vec![];
        let mut headers = vec![];
        let mut start = 1 + grids.len() * HEADER_WORDS;
        headers.extend((grids.len() as u32).to_le_bytes());
        for (shape, grid_values) in grids {
            let first = values.len();
            for v in grid_values {
                v.put(T::UNIT, &mut values);
            }
            let corner = shape.corner * METRE;
            let size = shape.size * METRE;
            for x in corner.iter().chain(size.iter()) {
                headers.extend((*x as f32).to_le_bytes());
            }
            for n in shape.cells {
                headers.extend(n.to_le_bytes());
            }
            headers.extend((shape.interpolation as u32).to_le_bytes());
            headers.extend((shape.padding as u32).to_le_bytes());
            headers.extend((start as u32).to_le_bytes());
            start += (values.len() - first) / 4;
        }
        headers.extend(values);
        headers
    }

    /// A number that changes whenever any grid in a field is added, changed or removed
    pub fn version(grids: impl Iterator<Item = (bevy::prelude::Entity, bevy::ecs::change_detection::Tick)>) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        for (entity, changed) in grids {
            entity.to_bits().hash(&mut hasher);
            changed.get().hash(&mut hasher);
        }
        hasher.finish()
    }
}

/// A component that gives values on a grid, for a [Field]. On the GPU, only the type of its values.
#[cfg(target_arch = "spirv")]
pub trait Grid {
    type Value: FieldValue;
}

/// All grids of type `T`, which a `#[per_atom]` function samples: on the GPU, the buffer that holds them all, as
/// words.
#[cfg(target_arch = "spirv")]
pub struct Field<'a, T: Grid> {
    words: &'a spirv_std::RuntimeArray<u32>,
    grid: core::marker::PhantomData<T>,
}
#[cfg(target_arch = "spirv")]
impl<'a, T: Grid> Field<'a, T> {
    #[inline(always)]
    pub fn new(words: &'a spirv_std::RuntimeArray<u32>) -> Self {
        Field {
            words,
            grid: core::marker::PhantomData,
        }
    }
    #[inline(always)]
    fn word(&self, at: usize) -> u32 {
        unsafe { *self.words.index(at) }
    }
    /// Whether there are no grids with values
    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.word(0) == 0
    }
    /// The sum of the values of every grid at `position`
    #[inline(always)]
    pub fn sample(&self, position: impl Into<Vector3>) -> T::Value {
        let position = position.into();
        let mut total = T::Value::zero();
        let grids = self.word(0) as usize;
        let mut g = 0;
        while g < grids {
            let h = 1 + g * HEADER_WORDS;
            let real = |at: usize| f32::from_bits(self.word(h + at));
            let shape = GridShape::new(
                Vector3::new(real(0), real(1), real(2)),
                Vector3::new(real(3), real(4), real(5)),
                [self.word(h + 6), self.word(h + 7), self.word(h + 8)],
                match self.word(h + 9) {
                    0 => Interpolation::None,
                    _ => Interpolation::Trilinear,
                },
                match self.word(h + 10) {
                    0 => Padding::ClampToEdge,
                    _ => Padding::Zero,
                },
            );
            let start = self.word(h + 11) as usize;
            total = total.plus(shape.sample(position, move |i| {
                T::Value::read(|at| self.word(at), start + i * T::Value::WORDS)
            }));
            g += 1;
        }
        total
    }
}
