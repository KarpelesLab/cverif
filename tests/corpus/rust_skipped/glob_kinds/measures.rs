//! A dependency with a trait that gives arrays another `len`, a record,
//! a constant of that record, and a module that re-exports the trait
//! under another name.
#![no_std]

pub trait Measure {
    fn len(&self) -> usize;
}

impl Measure for [u32; 4] {
    fn len(&self) -> usize {
        7
    }
}

pub struct Unit {
    pub scale: u32,
}

pub const METRE: Unit = Unit { scale: 100 };

pub const SIDES: u32 = 4;

pub fn double(x: u32) -> u32 {
    x.wrapping_mul(2)
}

pub mod prelude {
    pub use crate::Measure as _measures_Measure;
}

pub mod plain {
    pub const SIDES: u32 = 4;

    pub fn double(x: u32) -> u32 {
        x.wrapping_mul(2)
    }
}
