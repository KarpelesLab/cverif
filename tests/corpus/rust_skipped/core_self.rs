#![no_std]

// The declaration that no_std makes itself.
extern crate core;

pub mod sizes {
    // `core` is named beside an item of it: the name is the crate's, as
    // it is without the import.
    use core::{self, mem};

    #[inline(always)]
    pub fn words(x: u32) -> u32 {
        x.wrapping_add((mem::size_of::<u64>() + core::mem::size_of::<u16>()) as u32)
    }

    pub mod inner {
        use super::*;

        #[inline(always)]
        pub fn larger(x: u32, y: u32) -> u32 {
            core::cmp::max(words(x), y)
        }
    }
}

pub mod plain {
    use core;
    // With another `core` in the crate this could be another `str`.
    #[allow(unused_imports)]
    use core::str;

    #[inline(always)]
    pub fn aligned(x: u32) -> u32 {
        x.wrapping_mul(core::mem::align_of::<u64>() as u32)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn sized(x: u32, y: u32) -> u32 {
    sizes::inner::larger(x, y)
}

#[unsafe(no_mangle)]
pub extern "C" fn aligned(x: u32) -> u32 {
    plain::aligned(x)
}
