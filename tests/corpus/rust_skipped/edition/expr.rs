//! The macro definition decides what can begin an expression capture.
#![no_std]

macro_rules! expression {
    ($e:expr) => { 1 };
    ($($t:tt)*) => { 2 };
}

#[unsafe(no_mangle)]
pub fn underscore(x: u32) -> u32 {
    x.wrapping_add(expression!(_))
}

#[unsafe(no_mangle)]
pub fn inline_const(x: u32) -> u32 {
    x.wrapping_add(expression!(const { 4 }))
}

macro_rules! many {
    ([$($e:expr),+]) => { 3 };
    ([$($t:tt)*]) => { 4 };
}

#[unsafe(no_mangle)]
pub fn repeated(x: u32) -> u32 {
    x.wrapping_add(many!([1, const { 2 }, _]))
}

macro_rules! old {
    ($e:expr_2021) => { 5 };
    ($($t:tt)*) => { 6 };
}

#[unsafe(no_mangle)]
pub fn old_syntax(x: u32) -> u32 {
    x.wrapping_add(old!(_) + old!(const { 1 }) + old!((const { 1 })))
}
