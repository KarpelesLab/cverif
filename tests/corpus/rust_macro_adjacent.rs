#![no_std]

// The value ending one entry is immediately followed by the next type.
macro_rules! table {
    ($($t:ty, $msg:expr)*) => {
        0u32 $(+ tag!($t, $msg))*
    };
}
macro_rules! tag {
    ($ty:ty, $msg:expr) => { 1u32 };
}

#[unsafe(no_mangle)]
pub fn messages(x: u32) -> u32 {
    x ^ table! {
        core::num::NonZeroU8, "first"
        core::num::NonZeroU16, "second"
        core::num::NonZeroU32, "third"
    }
}

macro_rules! total {
    ($($t:ty, $n:expr)*) => {
        0u32 $(+ $n)*
    };
}

#[unsafe(no_mangle)]
pub fn values(x: u32) -> u32 {
    x ^ total! {
        u32, 2u32.wrapping_add(5) + 3
        u16, 8
        u8, 1u8 as u32
    }
}
