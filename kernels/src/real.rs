//! Numbers and vectors that per-atom functions use, so that one source compiles for both backends.
//!
//! On the CPU, [Real] is `f64`, [Vector3] and [Matrix3] are nalgebra's, and quantities are in SI units. In GPU
//! kernels, [Real] is `f32`, the vectors are the small types below, and quantities are in um, us, amu and gauss, in
//! which `f32` has no trouble (see [unit]). Constants written as `(SI value * unit) as Real` are worked out by the
//! compiler in `f64`, for whichever units apply. Write them as `const` items: inside a function, the compiler may
//! leave the `f64` arithmetic in the kernel, which many GPUs cannot run.

/// Size of the SI units in the units that physics is working in: one on the CPU.
pub mod unit {
    #[cfg(target_arch = "spirv")]
    pub use super::gpu_unit::*;
    #[cfg(not(target_arch = "spirv"))]
    pub use super::si::*;
}

/// Size of the SI units in the units of GPU kernels: um, us, amu and gauss.
pub mod gpu_unit {
    pub const METRE: f64 = 1.0e6;
    pub const SECOND: f64 = 1.0e6;
    pub const KILOGRAM: f64 = 1.0 / 1.6605e-27;
    pub const TESLA: f64 = 1.0e4;
    pub const KELVIN: f64 = 1.0;
    pub const NEWTON: f64 = KILOGRAM * METRE / (SECOND * SECOND);
    pub const JOULE: f64 = NEWTON * METRE;
    pub const WATT: f64 = JOULE / SECOND;
}

#[cfg(not(target_arch = "spirv"))]
mod si {
    pub const METRE: f64 = 1.0;
    pub const SECOND: f64 = 1.0;
    pub const KILOGRAM: f64 = 1.0;
    pub const TESLA: f64 = 1.0;
    pub const KELVIN: f64 = 1.0;
    pub const NEWTON: f64 = 1.0;
    pub const JOULE: f64 = 1.0;
    pub const WATT: f64 = 1.0;
}

#[cfg(not(target_arch = "spirv"))]
pub type Real = f64;
#[cfg(not(target_arch = "spirv"))]
pub type Vector3 = nalgebra::Vector3<f64>;
#[cfg(not(target_arch = "spirv"))]
pub type Matrix3 = nalgebra::Matrix3<f64>;

#[cfg(target_arch = "spirv")]
pub use device::*;

/// The types of GPU kernels. Only what the physics uses is here, with nalgebra's names.
#[cfg(target_arch = "spirv")]
mod device {
    use core::ops::*;
    pub use spirv_std::num_traits::Float;
    pub type Real = f32;

    /// Stands in for Bevy's `Component` in the bounds of type parameters, such as `FilterT: Component`, which only
    /// choose entities on the CPU.
    pub trait Component {}
    impl<T> Component for T {}

    #[repr(C)]
    #[derive(Copy, Clone, Default)]
    pub struct Vector3 {
        pub x: f32,
        pub y: f32,
        pub z: f32,
    }
    impl Vector3 {
        #[inline]
        pub fn new(x: f32, y: f32, z: f32) -> Self {
            Vector3 { x, y, z }
        }
        #[inline]
        pub fn zeros() -> Self {
            Self::new(0.0, 0.0, 0.0)
        }
        #[inline]
        pub fn x() -> Self {
            Self::new(1.0, 0.0, 0.0)
        }
        #[inline]
        pub fn y() -> Self {
            Self::new(0.0, 1.0, 0.0)
        }
        #[inline]
        pub fn z() -> Self {
            Self::new(0.0, 0.0, 1.0)
        }
        #[inline]
        pub fn dot(&self, o: &Self) -> f32 {
            self.x * o.x + self.y * o.y + self.z * o.z
        }
        #[inline]
        pub fn cross(&self, o: &Self) -> Self {
            Self::new(
                self.y * o.z - self.z * o.y,
                self.z * o.x - self.x * o.z,
                self.x * o.y - self.y * o.x,
            )
        }
        #[inline]
        pub fn component_mul(&self, o: &Self) -> Self {
            Self::new(self.x * o.x, self.y * o.y, self.z * o.z)
        }
        #[inline]
        pub fn norm_squared(&self) -> f32 {
            self.dot(self)
        }
        #[inline]
        pub fn norm(&self) -> f32 {
            self.norm_squared().sqrt()
        }
        #[inline]
        pub fn normalize(&self) -> Self {
            *self / self.norm()
        }
    }
    /// Implements an operator for values and references, as nalgebra does.
    macro_rules! both {
        ($op:ident, $f:ident, $rhs:ty, |$a:ident, $b:ident| $e:expr) => {
            impl $op<$rhs> for Vector3 {
                type Output = Vector3;
                #[inline]
                fn $f(self, $b: $rhs) -> Vector3 {
                    let $a = self;
                    $e
                }
            }
            impl $op<$rhs> for &Vector3 {
                type Output = Vector3;
                #[inline]
                fn $f(self, $b: $rhs) -> Vector3 {
                    let $a = *self;
                    $e
                }
            }
            impl $op<&$rhs> for Vector3 {
                type Output = Vector3;
                #[inline]
                fn $f(self, $b: &$rhs) -> Vector3 {
                    let ($a, $b) = (self, *$b);
                    $e
                }
            }
            impl $op<&$rhs> for &Vector3 {
                type Output = Vector3;
                #[inline]
                fn $f(self, $b: &$rhs) -> Vector3 {
                    let ($a, $b) = (*self, *$b);
                    $e
                }
            }
        };
    }
    both!(Add, add, Vector3, |a, b| Vector3::new(
        a.x + b.x,
        a.y + b.y,
        a.z + b.z
    ));
    both!(Sub, sub, Vector3, |a, b| Vector3::new(
        a.x - b.x,
        a.y - b.y,
        a.z - b.z
    ));
    both!(Mul, mul, f32, |a, s| Vector3::new(
        a.x * s,
        a.y * s,
        a.z * s
    ));
    both!(Div, div, f32, |a, s| Vector3::new(
        a.x / s,
        a.y / s,
        a.z / s
    ));
    impl Mul<Vector3> for f32 {
        type Output = Vector3;
        #[inline]
        fn mul(self, v: Vector3) -> Vector3 {
            v * self
        }
    }
    impl Mul<&Vector3> for f32 {
        type Output = Vector3;
        #[inline]
        fn mul(self, v: &Vector3) -> Vector3 {
            *v * self
        }
    }
    impl Neg for Vector3 {
        type Output = Vector3;
        #[inline]
        fn neg(self) -> Vector3 {
            Vector3::new(-self.x, -self.y, -self.z)
        }
    }
    impl AddAssign for Vector3 {
        #[inline]
        fn add_assign(&mut self, o: Self) {
            *self = *self + o;
        }
    }
    impl SubAssign for Vector3 {
        #[inline]
        fn sub_assign(&mut self, o: Self) {
            *self = *self - o;
        }
    }
    impl MulAssign<f32> for Vector3 {
        #[inline]
        fn mul_assign(&mut self, s: f32) {
            *self = *self * s;
        }
    }
    impl DivAssign<f32> for Vector3 {
        #[inline]
        fn div_assign(&mut self, s: f32) {
            *self = *self / s;
        }
    }

    /// A row vector, only to make a matrix: `a * b.transpose()`.
    #[derive(Copy, Clone)]
    pub struct RowVector3(Vector3);
    impl Vector3 {
        #[inline]
        pub fn transpose(&self) -> RowVector3 {
            RowVector3(*self)
        }
    }
    impl Mul<RowVector3> for Vector3 {
        type Output = Matrix3;
        #[inline]
        fn mul(self, r: RowVector3) -> Matrix3 {
            Matrix3 {
                columns: [self * r.0.x, self * r.0.y, self * r.0.z],
            }
        }
    }

    /// A 3x3 matrix, stored by column.
    #[repr(C)]
    #[derive(Copy, Clone, Default)]
    pub struct Matrix3 {
        columns: [Vector3; 3],
    }
    impl Matrix3 {
        #[inline]
        pub fn zeros() -> Self {
            Matrix3 {
                columns: [Vector3::zeros(); 3],
            }
        }
        #[inline]
        pub fn identity() -> Self {
            Matrix3 {
                columns: [Vector3::x(), Vector3::y(), Vector3::z()],
            }
        }
        #[inline]
        pub fn column(&self, i: usize) -> Vector3 {
            match i {
                0 => self.columns[0],
                1 => self.columns[1],
                _ => self.columns[2],
            }
        }
        #[inline]
        pub fn set_column(&mut self, i: usize, v: &Vector3) {
            match i {
                0 => self.columns[0] = *v,
                1 => self.columns[1] = *v,
                _ => self.columns[2] = *v,
            }
        }
        #[inline]
        pub fn transpose(&self) -> Self {
            let [a, b, c] = self.columns;
            Matrix3 {
                columns: [
                    Vector3::new(a.x, b.x, c.x),
                    Vector3::new(a.y, b.y, c.y),
                    Vector3::new(a.z, b.z, c.z),
                ],
            }
        }
    }
    impl Add for Matrix3 {
        type Output = Matrix3;
        #[inline]
        fn add(self, o: Matrix3) -> Matrix3 {
            Matrix3 {
                columns: [
                    self.columns[0] + o.columns[0],
                    self.columns[1] + o.columns[1],
                    self.columns[2] + o.columns[2],
                ],
            }
        }
    }
    impl Sub for Matrix3 {
        type Output = Matrix3;
        #[inline]
        fn sub(self, o: Matrix3) -> Matrix3 {
            self + o * -1.0
        }
    }
    impl Mul<Matrix3> for f32 {
        type Output = Matrix3;
        #[inline]
        fn mul(self, m: Matrix3) -> Matrix3 {
            m * self
        }
    }
    impl AddAssign for Matrix3 {
        #[inline]
        fn add_assign(&mut self, o: Matrix3) {
            *self = *self + o;
        }
    }
    impl Mul<Vector3> for Matrix3 {
        type Output = Vector3;
        #[inline]
        fn mul(self, v: Vector3) -> Vector3 {
            self.columns[0] * v.x + self.columns[1] * v.y + self.columns[2] * v.z
        }
    }
    impl Mul<f32> for Matrix3 {
        type Output = Matrix3;
        #[inline]
        fn mul(self, s: f32) -> Matrix3 {
            Matrix3 {
                columns: [
                    self.columns[0] * s,
                    self.columns[1] * s,
                    self.columns[2] * s,
                ],
            }
        }
    }

    /// 64-bit fixed point from two 32-bit integers. Range +-2^(31-BITS), resolution 2^-(32+BITS).
    ///
    /// Positions and velocities are added to on every step. In `f32` a small step added to a large value is rounded, and
    /// the error builds up; in fixed point it does not.
    #[repr(C)]
    #[derive(Copy, Clone, Default)]
    pub struct Fixed<const BITS: u32> {
        hi: i32,
        lo: u32,
    }
    const TWO32: f32 = 4_294_967_296.0;
    impl<const BITS: u32> Fixed<BITS> {
        #[inline]
        fn neg(self) -> Self {
            let lo = (!self.lo).wrapping_add(1);
            Fixed {
                hi: (!self.hi).wrapping_add((lo == 0) as i32),
                lo,
            }
        }
        #[inline]
        fn plus(self, o: Self) -> Self {
            let lo = self.lo.wrapping_add(o.lo);
            Fixed {
                hi: self.hi.wrapping_add(o.hi).wrapping_add((lo < o.lo) as i32),
                lo,
            }
        }
        #[inline]
        fn get(self) -> f32 {
            let a = if self.hi < 0 { self.neg() } else { self };
            let m = (a.hi as f32 + a.lo as f32 * (1.0 / TWO32)) * (1.0 / (1u32 << BITS) as f32);
            if self.hi < 0 {
                -m
            } else {
                m
            }
        }
        #[inline]
        fn of(d: f32) -> Self {
            let a = (if d < 0.0 { -d } else { d }) * (1u32 << BITS) as f32;
            let whole = a as i32;
            let f = Fixed {
                hi: whole,
                lo: ((a - whole as f32) * TWO32) as u32,
            };
            if d < 0.0 {
                f.neg()
            } else {
                f
            }
        }
    }
    /// A vector which is added to on every step, such as position. It turns into a [Vector3] in any other calculation.
    #[repr(C)]
    #[derive(Copy, Clone, Default)]
    pub struct Fixed3<const BITS: u32> {
        x: Fixed<BITS>,
        y: Fixed<BITS>,
        z: Fixed<BITS>,
    }
    impl<const BITS: u32> Fixed3<BITS> {
        #[inline]
        fn get(self) -> Vector3 {
            Vector3::new(self.x.get(), self.y.get(), self.z.get())
        }
        #[inline]
        pub fn dot(&self, o: &Vector3) -> f32 {
            self.get().dot(o)
        }
        #[inline]
        pub fn norm_squared(&self) -> f32 {
            self.get().norm_squared()
        }
        #[inline]
        pub fn norm(&self) -> f32 {
            self.get().norm()
        }
    }
    impl<const BITS: u32> From<Fixed3<BITS>> for Vector3 {
        #[inline]
        fn from(f: Fixed3<BITS>) -> Vector3 {
            f.get()
        }
    }
    /// The difference of two is exact, and only then rounded.
    impl<const BITS: u32> Sub for Fixed3<BITS> {
        type Output = Vector3;
        #[inline]
        fn sub(self, o: Self) -> Vector3 {
            Vector3::new(
                self.x.plus(o.x.neg()).get(),
                self.y.plus(o.y.neg()).get(),
                self.z.plus(o.z.neg()).get(),
            )
        }
    }
    impl<const BITS: u32> Sub<Vector3> for Fixed3<BITS> {
        type Output = Vector3;
        #[inline]
        fn sub(self, o: Vector3) -> Vector3 {
            self.get() - o
        }
    }
    impl<const BITS: u32> Sub<&Vector3> for &Fixed3<BITS> {
        type Output = Vector3;
        #[inline]
        fn sub(self, o: &Vector3) -> Vector3 {
            self.get() - *o
        }
    }
    impl<const BITS: u32> Mul<f32> for Fixed3<BITS> {
        type Output = Vector3;
        #[inline]
        fn mul(self, s: f32) -> Vector3 {
            self.get() * s
        }
    }
    impl<const BITS: u32> Add<Vector3> for Fixed3<BITS> {
        type Output = Self;
        #[inline]
        fn add(mut self, d: Vector3) -> Self {
            self += d;
            self
        }
    }
    impl<const BITS: u32> AddAssign<Vector3> for Fixed3<BITS> {
        #[inline]
        fn add_assign(&mut self, d: Vector3) {
            self.x = self.x.plus(Fixed::of(d.x));
            self.y = self.y.plus(Fixed::of(d.y));
            self.z = self.z.plus(Fixed::of(d.z));
        }
    }
}

/// How a value is held in a GPU buffer. It only differs from the value if that contains `bool`, or is
/// [Random](crate::random::Random).
pub trait Stored: Sized {
    type As: Copy;
    fn unpack(s: &Self::As) -> Self;
}
/// A [Stored] value that kernels can write.
pub trait Pack: Stored {
    fn pack(&self) -> Self::As;
}

/// An optional `#[other]` value: the value is meaningless unless `present` is 1.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Maybe<T> {
    pub present: u32,
    pub value: T,
}
impl<T: Stored> Stored for Option<T> {
    type As = Maybe<T::As>;
    #[inline]
    fn unpack(s: &Self::As) -> Self {
        if s.present != 0 {
            Some(T::unpack(&s.value))
        } else {
            None
        }
    }
}

/// `<T as Always<X>>::Is` is `X`, whatever `T`. Used to drop the type parameters of components in kernels.
pub trait Always<X> {
    type Is;
}
impl<T: ?Sized, X> Always<X> for T {
    type Is = X;
}
