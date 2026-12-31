#![no_std]

#[repr(C)]
pub struct Word<T>(pub T);

impl Word<u16> {
    #[inline(never)]
    pub fn bits(&self) -> u32 { self.0 as u32 ^ 7 }
}

impl Word<usize> {
    #[inline(never)]
    pub fn bits(&self) -> u32 { self.0 as u32 ^ 11 }
}

impl<T: Copy> Word<T> {
    #[inline(never)]
    pub fn fetch(&self) -> T { self.0 }
}

pub trait Mix<T> {
    fn mix(&self, x: T) -> u32;
}

impl Mix<u16> for Word<usize> {
    #[inline(never)]
    fn mix(&self, x: u16) -> u32 { self.0 as u32 ^ x as u32 ^ 17 }
}

pub mod records {
    #[repr(C)]
    pub struct Block<T, const N: usize>(pub [T; N]);
}

impl records::Block<u32, 4> {
    #[inline(never)]
    pub fn extra(&self) -> u32 { self.0[2] ^ 23 }
}

#[unsafe(no_mangle)]
pub fn small(p: &Word<u16>) -> u32 { p.bits() }

#[unsafe(no_mangle)]
pub fn wide(p: &Word<usize>) -> u32 { p.bits() }

#[unsafe(no_mangle)]
pub fn small_fetch(p: &Word<u16>) -> u16 { p.fetch() }

#[unsafe(no_mangle)]
pub fn wide_fetch(p: &Word<usize>) -> usize { p.fetch() }

#[unsafe(no_mangle)]
pub fn combine(p: &Word<usize>, x: u16) -> u32 { <Word<usize> as Mix<u16>>::mix(p, x) }

#[unsafe(no_mangle)]
pub fn extra(p: &records::Block<u32, 4>) -> u32 { p.extra() }

#[repr(C)]
pub struct Table<const N: usize>(pub [u32; N]);

pub trait Read {
    fn read(&self) -> u32;
}

impl<const N: usize> Read for Table<N> {
    #[inline(never)]
    fn read(&self) -> u32 { self.0[N - 1] ^ 31 }
}

#[unsafe(no_mangle)]
pub fn narrow_table(p: &Table<3>) -> u32 { p.read() }

#[unsafe(no_mangle)]
pub fn wide_table(p: &Table<8>) -> u32 { p.read() }
