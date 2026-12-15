#![no_std]

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Flag {
    On = 1,
    Off = 0,
}

#[unsafe(no_mangle)]
pub fn negate(x: Flag) -> Flag {
    match x {
        Flag::Off => Flag::On,
        Flag::On => Flag::Off,
    }
}

#[unsafe(no_mangle)]
pub fn select(x: Flag, a: u32, b: u32) -> u32 {
    if x == Flag::Off { a } else { b }
}

#[unsafe(no_mangle)]
pub fn compare(x: Flag, y: Flag) -> bool {
    x < y
}

#[unsafe(no_mangle)]
pub fn cmp(x: Flag, y: Flag) -> core::cmp::Ordering {
    x.cmp(&y)
}

#[unsafe(no_mangle)]
pub fn rank(x: Flag) -> u32 {
    x as u32
}

#[unsafe(no_mangle)]
pub fn stacked(a: u32, b: u32, c: u32, d: u8, x: Flag) -> u32 {
    a ^ b ^ c ^ d as u32 ^ x as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn c_flag(x: Flag) -> u32 {
    x as u32 ^ 42
}
