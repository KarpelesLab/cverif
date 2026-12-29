//! A glob over a dependency that has a trait, a record and a constant of
//! the record. Each is what a named import of it would be: the module
//! may have a trait in scope, and what is not modelled is not read.
#![no_std]

use measures::*;

#[unsafe(no_mangle)]
pub extern "C" fn sides(x: u32) -> u32 {
    double(x).wrapping_add(SIDES)
}

#[unsafe(no_mangle)]
pub extern "C" fn count(a: &[u32; 4]) -> usize {
    a.len()
}

#[unsafe(no_mangle)]
pub extern "C" fn scale(x: u32) -> u32 {
    x.wrapping_mul(METRE.scale)
}

pub mod quiet {
    #[unsafe(no_mangle)]
    pub extern "C" fn plain(a: &[u32; 4]) -> usize {
        a.len()
    }
}
