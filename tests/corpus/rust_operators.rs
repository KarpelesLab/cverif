#![no_std]

use core::ops::{Add as Plus, BitAnd, BitOr, BitXor, Div, Mul, Rem, Shl, Shr, Sub};

#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct Word(pub u32);

impl Plus for Word {
    type Output = Self;

    #[inline(never)]
    fn add(self, rhs: Self) -> Self::Output {
        Self(self.0.wrapping_add(rhs.0) ^ 17)
    }
}

impl Plus<u32> for Word {
    type Output = Self;

    #[inline(never)]
    fn add(self, rhs: u32) -> Self::Output {
        Self(self.0 ^ rhs ^ 5)
    }
}

impl Word {
    #[inline(always)]
    fn add(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl Sub<Word> for Word {
    type Output = u32;

    #[inline(always)]
    fn sub(self, rhs: Self) -> Self::Output {
        self.0.wrapping_sub(rhs.0) ^ 2
    }
}

#[unsafe(no_mangle)]
pub fn combine(x: u32, y: u32) -> <Word as core::ops::Sub>::Output {
    (Word(x) + Word(y) + 3) - Word(y)
}

#[unsafe(no_mangle)]
pub fn inherent(x: u32, y: u32) -> u32 {
    Word(x).add(Word(y)).0
}

#[unsafe(no_mangle)]
pub fn ordered(mut left: Word, y: u32) -> u32 {
    left - {
        left.0 = y;
        left
    }
}

impl Mul for Word {
    type Output = Self;

    #[inline(always)]
    fn mul(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl Div<u32> for Word {
    type Output = Self;

    #[inline(always)]
    fn div(self, rhs: u32) -> Self {
        Self(self.0.wrapping_add(rhs))
    }
}

impl Rem for Word {
    type Output = u32;

    #[inline(always)]
    fn rem(self, rhs: Self) -> Self::Output {
        self.0 ^ rhs.0
    }
}

#[unsafe(no_mangle)]
pub fn arithmetic(x: u32, y: u32, z: u32) -> u32 {
    Word(x) * Word(y) / z % Word(y)
}

impl BitAnd for Word {
    type Output = Self;

    #[inline(always)]
    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & !rhs.0)
    }
}

impl BitOr for Word {
    type Output = Self;

    #[inline(always)]
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 ^ rhs.0)
    }
}

impl BitXor for Word {
    type Output = Self;

    #[inline(always)]
    fn bitxor(self, rhs: Self) -> Self {
        Self(self.0.wrapping_add(rhs.0))
    }
}

impl Shl<u8> for Word {
    type Output = Self;

    #[inline(never)]
    fn shl(self, rhs: u8) -> Self {
        Self(self.0.rotate_left(rhs as u32) ^ 23)
    }
}

impl Shr<u8> for Word {
    type Output = Self;

    #[inline(always)]
    fn shr(self, rhs: u8) -> Self {
        Self(self.0.rotate_right(rhs as u32))
    }
}

#[unsafe(no_mangle)]
pub fn bits(x: u32, y: u32, z: u32, n: u8) -> u32 {
    (Word(x) << n & Word(y) | Word(z) ^ Word(y) >> 3).0
}

#[inline(always)]
fn bump(x: &mut u32) -> Word {
    *x = (*x).wrapping_add(7);
    Word(*x)
}

#[unsafe(no_mangle)]
pub fn calls(x: &mut u32) -> u32 {
    bump(x) - bump(x)
}

use core::ops::{Neg as Invert, Not};

impl Invert for Word {
    type Output = Self;

    #[inline(never)]
    fn neg(self) -> Self::Output {
        Self(self.0.wrapping_sub(13))
    }
}

impl Not for Word {
    type Output = u32;

    #[inline(never)]
    fn not(self) -> Self::Output {
        self.0.rotate_left(3) ^ 67
    }
}

#[unsafe(no_mangle)]
pub fn unary(x: u32, y: u32) -> <Word as Not>::Output {
    !-Word(x) ^ y
}
