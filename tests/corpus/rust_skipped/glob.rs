#![no_std]

pub mod _export {
    /// A re-export of core::*
    pub mod _core {
        pub use core::*;
    }
}

mod prelude {
    pub use core::*;
    // A name the module declares comes before the one the glob brings.
    pub mod hint {
        pub fn black_box(x: u32) -> u32 {
            x.wrapping_mul(3)
        }
        // `super` names the module of the glob: this is the item of core.
        pub fn clamped(x: u32) -> u32 {
            super::cmp::min(x, 100)
        }
    }
    pub use crate::tools::swap as replace;
    pub use self::cmp::min as least;
}

mod tools {
    pub fn swap(a: u32, b: u32) -> u32 {
        a.rotate_left(b & 31)
    }
}

use prelude::mem;

#[unsafe(no_mangle)]
pub extern "C" fn larger(a: u32, b: u32) -> u32 {
    prelude::cmp::max(a, b)
}

#[unsafe(no_mangle)]
pub extern "C" fn smaller(a: u32, b: u32) -> u32 {
    crate::_export::_core::cmp::min(a, b)
}

#[unsafe(no_mangle)]
pub extern "C" fn least(a: u32, b: u32) -> u32 {
    prelude::least(a, b ^ 1)
}

#[unsafe(no_mangle)]
pub extern "C" fn local(x: u32) -> u32 {
    prelude::hint::black_box(x)
}

#[unsafe(no_mangle)]
pub extern "C" fn clamped(x: u32) -> u32 {
    prelude::hint::clamped(x)
}

#[unsafe(no_mangle)]
pub extern "C" fn named(a: u32, b: u32) -> u32 {
    prelude::replace(a, b)
}

#[unsafe(no_mangle)]
pub extern "C" fn exchanged(a: &mut u32, b: &mut u32) -> u32 {
    mem::swap(a, b);
    self::prelude::mem::replace(a, 7)
}
