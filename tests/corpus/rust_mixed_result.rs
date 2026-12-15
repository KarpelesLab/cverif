#![no_std]
use core::task::Poll;

#[unsafe(no_mangle)]
pub fn packed(x: u16, y: u8, ok: bool) -> Result<u16, u8> {
    if ok { Ok(x) } else { Err(y) }
}

#[unsafe(no_mangle)]
pub fn flip(x: Result<i8, u16>) -> Result<u16, i8> {
    match x {
        Ok(n) => Err(n ^ 7),
        Err(e) => Ok(e ^ 11),
    }
}

#[unsafe(no_mangle)]
pub fn choose(x: Result<u32, i8>) -> u32 {
    match x {
        Ok(n) if n != 17 => n,
        Err(e) => e as u32,
        _ => 5,
    }
}

#[unsafe(no_mangle)]
pub fn lift(x: Result<u8, i16>) -> Result<u16, i32> {
    Ok(u16::from(x?) ^ 40)
}

#[unsafe(no_mangle)]
pub fn halfword_tag(x: i16, y: u32) -> Result<i16, u32> {
    if x == 9 { Err(y ^ 23) } else { Ok(x) }
}

#[unsafe(no_mangle)]
pub fn chain(x: Result<u8, u8>) -> Result<u32, u32> {
    x.map(u32::from).map_err(u32::from)
}

#[unsafe(no_mangle)]
pub fn indirect(x: Result<i32, u16>) -> Result<i64, u32> {
    x.map(i64::from).map_err(u32::from)
}

#[unsafe(no_mangle)]
pub fn large(x: Result<u64, u8>) -> u64 {
    x.unwrap_or(300)
}

#[unsafe(no_mangle)]
pub fn propagate(x: Result<i64, i16>) -> Result<i64, i64> {
    Ok(x? ^ 18)
}

#[unsafe(no_mangle)]
pub fn long_pair(x: Result<u64, i64>) -> u64 {
    x.unwrap_or_else(|e| e as u64 ^ 15)
}

#[unsafe(no_mangle)]
pub fn long_unit(x: Result<(), u64>) -> Result<(), u64> {
    x.map_err(|n| n ^ 3)
}

#[unsafe(no_mangle)]
pub fn long_option(x: Option<u64>) -> Option<u64> {
    x.map(|n| n ^ 12)
}

#[unsafe(no_mangle)]
pub fn long_poll(p: Poll<i64>) -> Poll<i64> {
    p.map(|n| n ^ 14)
}

#[unsafe(no_mangle)]
pub fn long_absent(x: u64) -> Option<u64> {
    if x == 0 { None } else { Some(x) }
}

#[unsafe(no_mangle)]
pub fn long_conditional(x: Option<u64>) -> u64 {
    x.unwrap_or(101)
}
