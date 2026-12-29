//! A module gives the trait of a dependency the name `Size`, and the root
//! takes it by a glob while it has a constant `Size` of its own. The
//! constant stands before a constant only: the trait is in scope, and
//! `a.len()` is its method.
#![no_std]
#![allow(non_upper_case_globals)]

mod names {
    pub use measures::Measure as Size;
}

use names::*;

const Size: u32 = 9;

#[unsafe(no_mangle)]
pub extern "C" fn count(a: &[u32; 4]) -> usize {
    a.len()
}

#[unsafe(no_mangle)]
pub extern "C" fn nine() -> u32 {
    Size
}
