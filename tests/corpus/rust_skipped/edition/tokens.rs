//! A C string literal and a raw lifetime are one token from Rust 2021 on.
//! Before, `c"x"` is a name and a string, and `'r#x` a lifetime, `#` and a
//! name, which is what a macro counts.
#![no_std]

macro_rules! count {
    ($a:tt) => {
        1
    };
    ($a:tt $b:tt) => {
        2
    };
    ($a:tt $b:tt $c:tt) => {
        3
    };
}

#[unsafe(no_mangle)]
pub fn string(x: u32) -> u32 {
    x.wrapping_add(count!(c"x"))
}

#[unsafe(no_mangle)]
pub fn lifetime(x: u32) -> u32 {
    x.wrapping_add(count!('r#x))
}
