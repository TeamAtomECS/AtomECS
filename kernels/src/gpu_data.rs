//! How components are turned into the bytes that GPU kernels read, and back. Only used on the CPU.
//!
//! `#[gpu_component]` implements [GpuData] for a struct, from [Leaf] for each of its fields. Conversion from SI to the
//! units of kernels happens here, in `f64`, and nowhere else.
use std::marker::PhantomData;

/// One field of a component.
pub trait Leaf: Sized {
    /// Bytes in a buffer
    fn size(fixed: Option<u32>) -> usize;
    /// `unit` is the size of the SI unit in kernel units. `fixed` is the number of whole bits to drop, for fixed point.
    fn put(&self, unit: f64, fixed: Option<u32>, out: &mut Vec<u8>);
    fn get(from: &mut &[u8], unit: f64, fixed: Option<u32>) -> Self;
}

fn word(from: &mut &[u8]) -> [u8; 4] {
    let (a, b) = from.split_at(4);
    *from = b;
    a.try_into().unwrap()
}

impl Leaf for f64 {
    fn size(fixed: Option<u32>) -> usize {
        if fixed.is_some() {
            8
        } else {
            4
        }
    }
    fn put(&self, unit: f64, fixed: Option<u32>, out: &mut Vec<u8>) {
        match fixed {
            None => out.extend(((self * unit) as f32).to_le_bytes()),
            Some(bits) => {
                let n = (self * unit * 2f64.powi(32 + bits as i32)).round() as i64;
                out.extend(((n >> 32) as i32).to_le_bytes());
                out.extend((n as u32).to_le_bytes());
            }
        }
    }
    fn get(from: &mut &[u8], unit: f64, fixed: Option<u32>) -> f64 {
        let a = word(from);
        match fixed {
            None => f32::from_le_bytes(a) as f64 / unit,
            Some(bits) => {
                let n =
                    ((i32::from_le_bytes(a) as i64) << 32) | u32::from_le_bytes(word(from)) as i64;
                n as f64 / 2f64.powi(32 + bits as i32) / unit
            }
        }
    }
}

impl Leaf for nalgebra::Vector3<f64> {
    fn size(fixed: Option<u32>) -> usize {
        3 * f64::size(fixed)
    }
    fn put(&self, unit: f64, fixed: Option<u32>, out: &mut Vec<u8>) {
        for x in self.iter() {
            x.put(unit, fixed, out)
        }
    }
    fn get(from: &mut &[u8], unit: f64, fixed: Option<u32>) -> Self {
        let mut g = || f64::get(from, unit, fixed);
        Self::new(g(), g(), g())
    }
}

/// By column, as in kernels.
impl Leaf for nalgebra::Matrix3<f64> {
    fn size(_: Option<u32>) -> usize {
        36
    }
    fn put(&self, unit: f64, _: Option<u32>, out: &mut Vec<u8>) {
        for x in self.iter() {
            x.put(unit, None, out)
        }
    }
    fn get(from: &mut &[u8], unit: f64, _: Option<u32>) -> Self {
        Self::from_iterator((0..9).map(|_| f64::get(from, unit, None)))
    }
}

macro_rules! whole {
    ($($t:ty),*) => {
        $(impl Leaf for $t {
            fn size(_: Option<u32>) -> usize {
                4
            }
            fn put(&self, _: f64, _: Option<u32>, out: &mut Vec<u8>) {
                out.extend(self.to_le_bytes())
            }
            fn get(from: &mut &[u8], _: f64, _: Option<u32>) -> Self {
                <$t>::from_le_bytes(word(from))
            }
        })*
    };
}
whole!(i32, u32);

impl Leaf for bool {
    fn size(_: Option<u32>) -> usize {
        4
    }
    fn put(&self, _: f64, _: Option<u32>, out: &mut Vec<u8>) {
        out.extend((*self as u32).to_le_bytes())
    }
    fn get(from: &mut &[u8], _: f64, _: Option<u32>) -> Self {
        u32::from_le_bytes(word(from)) != 0
    }
}

impl<T> Leaf for PhantomData<T> {
    fn size(_: Option<u32>) -> usize {
        0
    }
    fn put(&self, _: f64, _: Option<u32>, _: &mut Vec<u8>) {}
    fn get(_: &mut &[u8], _: f64, _: Option<u32>) -> Self {
        PhantomData
    }
}

/// A component inside another, such as the [Force](crate::atom::Force) in [OldForce](crate::integrator::OldForce).
/// It has units of its own.
impl<T: GpuData> Leaf for T {
    fn size(_: Option<u32>) -> usize {
        T::size()
    }
    fn put(&self, _: f64, _: Option<u32>, out: &mut Vec<u8>) {
        GpuData::put(self, out)
    }
    fn get(from: &mut &[u8], _: f64, _: Option<u32>) -> Self {
        GpuData::get(from)
    }
}

/// A component, or resource, that GPU kernels can read. Implemented by `#[gpu_component]`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be used in a GPU kernel",
    note = "add `#[gpu_component]` to its definition"
)]
pub trait GpuData: Copy + Send + Sync + 'static {
    /// Bytes in a buffer
    fn size() -> usize;
    fn put(&self, out: &mut Vec<u8>);
    fn get(from: &mut &[u8]) -> Self;
    /// The component has hooks which tell the GPU backend whenever an atom gains or loses it. `#[gpu_component]` adds
    /// them to components. Without them, the GPU backend adds observers, which cost more.
    const HAS_GPU_HOOKS: bool = false;
    /// For a flag, made by `#[gpu_component(flag)]`: raises it.
    const RAISE: Option<fn(&mut Self)> = None;
}

/// A component of one `bool` that kernels only ever raise (set to `true`). Made by `#[gpu_component(flag)]`.
///
/// Since a raised flag stays raised, the GPU backend reads flags back by listing the atoms whose flag is raised, and
/// raising the flag of each on the CPU, rather than copying the value of every atom.
pub trait Flag {
    fn is_raised(&self) -> bool;
}
