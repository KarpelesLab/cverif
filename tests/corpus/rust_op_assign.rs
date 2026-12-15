#![no_std]

use core::ops::{
    AddAssign as Accumulate, BitAndAssign, BitOrAssign, BitXorAssign, DivAssign, MulAssign, RemAssign, ShlAssign,
    ShrAssign, SubAssign,
};

#[repr(transparent)]
pub struct Word(pub u32);

impl Accumulate for Word {
    #[inline(never)]
    fn add_assign(&mut self, rhs: Self) {
        self.0 = self.0.wrapping_add(rhs.0) ^ 17;
    }
}

impl Accumulate<u32> for Word {
    #[inline(never)]
    fn add_assign(&mut self, rhs: u32) {
        self.0 ^= rhs.rotate_right(5);
    }
}

impl SubAssign for Word {
    #[inline(always)]
    fn sub_assign(&mut self, rhs: Self) {
        self.0 ^= rhs.0;
    }
}

impl MulAssign for Word {
    #[inline(always)]
    fn mul_assign(&mut self, rhs: Self) {
        self.0 = self.0.wrapping_add(rhs.0);
    }
}

impl DivAssign for Word {
    #[inline(always)]
    fn div_assign(&mut self, rhs: Self) {
        self.0 = self.0.wrapping_sub(rhs.0);
    }
}

impl RemAssign for Word {
    #[inline(always)]
    fn rem_assign(&mut self, rhs: Self) {
        self.0 ^= rhs.0.wrapping_add(29);
    }
}

#[unsafe(no_mangle)]
pub fn arithmetic(x: &mut Word, y: u32, z: u32) {
    *x += Word(y);
    *x -= Word(z);
    *x *= Word(3);
    *x /= Word(y);
    *x %= Word(z)
}

impl BitAndAssign for Word {
    #[inline(always)]
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= !rhs.0;
    }
}

impl BitOrAssign for Word {
    #[inline(always)]
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 ^= rhs.0;
    }
}

impl BitXorAssign for Word {
    #[inline(always)]
    fn bitxor_assign(&mut self, rhs: Self) {
        self.0 = self.0.wrapping_add(rhs.0);
    }
}

impl ShrAssign<u8> for Word {
    #[inline(always)]
    fn shr_assign(&mut self, rhs: u8) {
        self.0 = self.0.rotate_right(rhs as u32);
    }
}

impl ShlAssign<u8> for Word {
    #[inline(never)]
    fn shl_assign(&mut self, rhs: u8) {
        self.0 = self.0.rotate_left(rhs as u32) ^ 11;
    }
}

#[unsafe(no_mangle)]
pub fn bits(x: u32, y: u32, z: u32, n: u8) -> u32 {
    let mut a = Word(x);
    a &= Word(y);
    a |= Word(z);
    a ^= Word(y);
    a >>= n;
    a <<= 3;
    a.0
}

#[inline(always)]
fn select(x: &mut Word, state: &mut u32) -> *mut Word {
    *state = (*state).wrapping_add(19);
    x as *mut Word
}

#[unsafe(no_mangle)]
pub fn order(x: u32, mut state: u32) -> u32 {
    let mut word = Word(x);
    unsafe {
        *select(&mut word, &mut state) += {
            state = state.rotate_left(2);
            state
        };
    }
    word.0 ^ state
}

#[unsafe(no_mangle)]
pub fn read_before_write(x: &mut Word) {
    *x += x.0
}

#[unsafe(no_mangle)]
pub fn by_trait(x: &mut Word, y: u32) {
    Accumulate::add_assign(x, y)
}
