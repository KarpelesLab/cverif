//! A path of a `use` without `::` starts at the root of the crate in Rust
//! 2015 and in its own module from Rust 2018 on. Here both have a `unit`.
#![no_std]

pub mod unit {
    pub const SIZE: u32 = 2;
}

pub mod inner {
    pub mod unit {
        pub const SIZE: u32 = 3;
    }

    use unit::SIZE;

    #[unsafe(no_mangle)]
    pub extern "C" fn size(x: u32) -> u32 {
        x.wrapping_add(SIZE)
    }
}
