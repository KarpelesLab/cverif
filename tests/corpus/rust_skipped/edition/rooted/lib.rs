//! An import that a macro of a dependency writes, in a module that has a
//! `unit` under a root that has one too.
#![no_std]

pub mod unit {
    pub const SIZE: u32 = 2;
}

pub mod inner {
    pub mod unit {
        pub const SIZE: u32 = 3;
    }

    words::take_size!();

    #[unsafe(no_mangle)]
    pub extern "C" fn size(x: u32) -> u32 {
        x.wrapping_add(SIZE)
    }
}
