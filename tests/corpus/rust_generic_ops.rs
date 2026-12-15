#![no_std]

use core::ops::{Add, AddAssign, BitXor, Neg, Not, Sub};

#[repr(transparent)]
pub struct Word<T>(pub T);

impl<T: Add<Output = T>> Add for Word<T> {
    type Output = Self;
    #[inline(never)]
    fn add(self, rhs: Self) -> Self::Output {
        Self(self.0 + rhs.0)
    }
}

impl<T: Sub<Output = T>> Sub<T> for Word<T> {
    type Output = T;
    #[inline(never)]
    fn sub(self, rhs: T) -> Self::Output {
        self.0 - rhs
    }
}

impl<T> Neg for Word<T>
where
    T: Neg<Output = T>,
{
    type Output = Self;
    #[inline(never)]
    fn neg(self) -> Self::Output {
        Self(-self.0)
    }
}

impl<T: Not<Output = T>> Not for Word<T> {
    type Output = T;
    #[inline(never)]
    fn not(self) -> Self::Output {
        !self.0
    }
}

impl<T: AddAssign> AddAssign<T> for Word<T> {
    #[inline(never)]
    fn add_assign(&mut self, rhs: T) {
        self.0 += rhs;
    }
}

#[repr(transparent)]
pub struct Salt<const N: usize>(pub u32);

impl<const WIDTH: usize> BitXor for Salt<WIDTH> {
    type Output = u32;
    #[inline(never)]
    fn bitxor(self, rhs: Self) -> Self::Output {
        self.0 ^ rhs.0 ^ WIDTH as u32
    }
}

#[unsafe(no_mangle)]
pub fn add(x: Word<u32>, y: Word<u32>) -> u32 {
    (x + y).0
}

#[unsafe(no_mangle)]
pub fn sum(x: Word<i32>, y: Word<i32>) -> i32 {
    (x + y).0
}

#[unsafe(no_mangle)]
pub fn sub(x: Word<u32>, y: u32) -> u32 {
    x - y
}

#[unsafe(no_mangle)]
pub fn neg(x: Word<i32>) -> i32 {
    (-x).0
}

#[unsafe(no_mangle)]
pub fn invert(x: Word<u16>) -> u16 {
    !x
}

#[unsafe(no_mangle)]
pub fn increment(x: &mut Word<u32>, y: u32) {
    *x += y;
}

#[unsafe(no_mangle)]
pub fn salted(x: Salt<3>, y: Salt<3>) -> u32 {
    x ^ y
}

#[unsafe(no_mangle)]
pub fn salted2(x: Salt<5>, y: Salt<5>) -> u32 {
    x ^ y
}

#[repr(transparent)]
pub struct Mark<T, const N: usize>(pub T);

type Alias<T, const K: usize> = Mark<T, K>;

impl<const WIDTH: usize, U> Add<Mark<U, WIDTH>> for Alias<U, WIDTH> {
    type Output = U;
    #[inline(never)]
    fn add(self, other: Self) -> Self::Output {
        other.0
    }
}

#[unsafe(no_mangle)]
pub fn marked(x: Mark<u32, 4>, y: Mark<u32, 4>) -> u32 {
    x + y
}

impl Add<u32> for Mark<u32, 4> {
    type Output = u32;
    #[inline(never)]
    fn add(self, rhs: u32) -> u32 {
        self.0 ^ rhs ^ 31
    }
}

impl Add<u32> for Mark<usize, 4> {
    type Output = u32;
    #[inline(never)]
    fn add(self, rhs: u32) -> u32 {
        self.0 as u32 ^ rhs ^ 47
    }
}

#[unsafe(no_mangle)]
pub fn index(x: Mark<usize, 4>, y: u32) -> u32 {
    x + y
}

#[unsafe(no_mangle)]
pub fn value(x: Mark<u32, 4>, y: u32) -> u32 {
    x + y
}

#[repr(C)]
pub struct Pair<A, B> {
    x: A,
    y: B,
}

impl<B, A> Sub for Pair<A, B> {
    type Output = A;
    #[inline(never)]
    fn sub(self, _rhs: Self) -> A {
        self.x
    }
}

#[unsafe(no_mangle)]
pub fn pair(x: Pair<u32, i32>, y: Pair<u32, i32>) -> u32 {
    x - y
}

// Only Delta<u32> is needed, while several Word<T> types are in use.
#[repr(transparent)]
pub struct Delta<T>(pub T);

impl<T> core::ops::BitAnd<Delta<T>> for Word<T> {
    type Output = T;

    #[inline(never)]
    fn bitand(self, delta: Delta<T>) -> T {
        delta.0
    }
}

#[unsafe(no_mangle)]
pub fn extract(x: Word<u32>, y: Delta<u32>) -> u32 {
    x & y
}
