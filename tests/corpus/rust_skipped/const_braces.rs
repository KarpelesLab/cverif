#![no_std]

pub struct Buffer<const N: usize>;

impl<const N: usize> Buffer<N> {
    pub const fn width() -> usize {
        N * 2
    }
}

// The braces hold a const argument. The body of the impl comes after them.
#[cfg(target_pointer_width = "32")]
impl Buffer<{ 2 + 2 }> {
    pub const fn four() -> u32 {
        4
    }
}

// Left out of this build, with its body.
#[cfg(target_pointer_width = "64")]
impl Buffer<{ 2 + 2 }> {
    pub const fn four() -> u32 {
        5
    }
}

pub trait Scale {
    fn scale(x: u32) -> u32;
}

impl Scale for Buffer<{ 1 + 2 }> {
    fn scale(x: u32) -> u32 {
        x.wrapping_mul(3)
    }
}

impl Scale for Buffer<{ 2 + 2 }> {
    fn scale(x: u32) -> u32 {
        x.wrapping_mul(5)
    }
}

pub fn marker() -> Buffer<{ 1 + 2 }> {
    Buffer
}

#[unsafe(no_mangle)]
pub extern "C" fn doubled(x: u32) -> u32 {
    x.wrapping_add(Buffer::<8>::width() as u32)
}

#[unsafe(no_mangle)]
pub extern "C" fn four(x: u32) -> u32 {
    x ^ Buffer::<{ 2 + 2 }>::four()
}

#[unsafe(no_mangle)]
pub extern "C" fn scaled(x: u32) -> u32 {
    <Buffer<{ 1 + 2 }> as Scale>::scale(x)
}

#[unsafe(no_mangle)]
pub extern "C" fn last(x: u32) -> u32 {
    x.wrapping_sub(9)
}
