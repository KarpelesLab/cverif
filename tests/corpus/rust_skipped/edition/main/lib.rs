//! `::shape` is the crate `shape` from Rust 2018 on, and the module
//! `shape` of this crate in Rust 2015, where every path of a `use`
//! starts at the root. The two have a different `SIDES`.
#![no_std]

mod shape;

use crate::shape::LOCAL;
use ::shape::SIDES;

#[unsafe(no_mangle)]
pub extern "C" fn sides(x: u32) -> u32 {
    x.wrapping_mul(SIDES).wrapping_add(LOCAL)
}

#[unsafe(no_mangle)]
pub extern "C" fn inner(x: u32) -> u32 {
    shape::scaled(x)
}
