#![no_std]
use core::num::NonZeroU32;

#[unsafe(no_mangle)]
pub fn flat(a: Option<u32>, enabled: bool) -> Option<u32> {
    enabled.then_some(a).flatten()
}

#[unsafe(no_mangle)]
pub fn checked(a: Option<u32>, b: u32) -> Option<u32> {
    a.map(|x| x.checked_add(b)).flatten()
}

#[unsafe(no_mangle)]
pub fn distinguish(x: u32, t: u8) -> u32 {
    let a: Option<Option<u32>> = if t == 0 {
        None
    } else if t == 1 {
        Some(None)
    } else {
        Some(Some(x))
    };
    match a {
        Some(Some(n)) => n,
        Some(None) => 7,
        None => 19,
    }
}

#[unsafe(no_mangle)]
pub fn fallback(a: Option<bool>, b: bool) -> Option<bool> {
    let x: Option<Option<bool>> = if b { Some(a) } else { None };
    x.unwrap_or_default()
}

#[unsafe(no_mangle)]
pub fn niche(a: Option<NonZeroU32>, b: bool) -> Option<NonZeroU32> {
    let x: Option<Option<NonZeroU32>> = b.then_some(a);
    x.flatten()
}

#[unsafe(no_mangle)]
pub fn pair(x: Option<u8>, y: Option<u32>) -> u32 {
    x.zip(y).map_or(7, |(a, b)| (a as u32) ^ b)
}

#[unsafe(no_mangle)]
pub fn split(x: Option<u32>, y: Option<u32>) -> u32 {
    let (a, b) = x.zip(y).unzip();
    a.unwrap_or(9) ^ b.unwrap_or(2)
}

#[unsafe(no_mangle)]
pub fn tup(x: u32, y: i32, b: bool) -> (u32, i32) {
    let a: Option<(u32, i32)> = if b { Some((x, y)) } else { None };
    a.unwrap_or_default()
}

#[unsafe(no_mangle)]
pub fn zipped(x: Option<u32>, p: &mut u32) -> u32 {
    x.zip({
        *p = 9;
        Some(*p)
    })
    .map_or(2, |(a, b)| a ^ b)
}
