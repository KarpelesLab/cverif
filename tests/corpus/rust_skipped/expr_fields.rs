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

mod limits {
    pub fn upper(x: u32, y: u32) -> u32 {
        x.wrapping_add(y)
    }
}

macro_rules! select {
    ($value:ident in $min:literal.. $max:expr => $offset:ident) => {
        $max.wrapping_add($offset)
    };
    ($value:ident => $offset:ident) => { $value };
}

#[unsafe(no_mangle)]
pub extern "C" fn through_call(x: u32, y: u32) -> u32 {
    select!(x in 0..limits::upper(x, y) => x)
}

macro_rules! arity {
    ($a:expr, $b:expr) => { 2u32 };
    ($a:expr) => { 1u32 };
}

#[unsafe(no_mangle)]
pub extern "C" fn qualified(x: u32) -> u32 {
    x ^ arity!(<Pair as Metric<u8, u16>>::SIZE, <Pair as Metric<u8, u16>>::ALIGN)
}
