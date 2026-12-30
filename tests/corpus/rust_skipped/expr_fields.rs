#![no_std]

struct Pair {
    lo: u32,
    hi: u32,
}

macro_rules! combine {
    ($pair:expr) => { combine!($pair.lo, $pair.hi) };
    ($a:expr, $b:expr) => { $a.wrapping_add($b) };
}

#[unsafe(no_mangle)]
pub extern "C" fn combined(x: u32, y: u32) -> u32 {
    let pair = Pair { lo: x, hi: y };
    combine!(pair)
}

macro_rules! choose {
    ($first:expr, $second:expr) => { $second };
    ($fallback:expr) => { $fallback };
}

#[unsafe(no_mangle)]
pub extern "C" fn second(x: u32, y: u32) -> u32 {
    let pair = Pair { lo: x, hi: y };
    choose!(pair.lo, pair.hi)
}
