#![no_std]
use core::num::NonZeroU32;

#[unsafe(no_mangle)]
pub fn either(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    a.or(b)
}

#[unsafe(no_mangle)]
pub fn both(a: Option<u32>, b: Option<u8>) -> Option<u8> {
    a.and(b)
}

#[unsafe(no_mangle)]
pub fn exclusive(a: Option<u16>, b: Option<u16>) -> Option<u16> {
    a.xor(b)
}

#[unsafe(no_mangle)]
pub fn xor_niche(a: Option<NonZeroU32>, b: Option<NonZeroU32>) -> Option<NonZeroU32> {
    a.xor(b)
}

#[unsafe(no_mangle)]
pub fn and_unit(a: Option<()>, b: Option<u32>) -> Option<u32> {
    a.and(b)
}

#[unsafe(no_mangle)]
pub fn or_default(a: Option<u32>) -> u32 {
    a.or(Some(7)).unwrap_or(4)
}

#[unsafe(no_mangle)]
pub fn any_result(x: Result<u32, i32>, y: Result<u32, u32>) -> Result<u32, u32> {
    x.or(y)
}

#[unsafe(no_mangle)]
pub fn second(x: Result<u32, i32>, y: Result<i32, i32>) -> Result<i32, i32> {
    x.and(y)
}

#[unsafe(no_mangle)]
pub fn constant(x: Result<u32, i32>) -> Result<i32, i32> {
    x.and(Ok(7i32))
}

#[unsafe(no_mangle)]
pub fn other(x: Result<u32, i32>) -> Result<u32, u32> {
    x.or(Err(8u32))
}

#[unsafe(no_mangle)]
pub fn ordered(x: Option<u32>, p: &mut u32) -> u32 {
    {
        *p = 3;
        x
    }
    .or({
        *p += 5;
        Some(*p)
    })
    .unwrap_or(9)
}

#[unsafe(no_mangle)]
pub fn inspect(x: Option<u32>, p: &mut u32) -> Option<u32> {
    x.inspect(|n| *p = *n)
}

#[unsafe(no_mangle)]
pub fn select(x: Option<u32>, limit: u32) -> Option<u32> {
    x.filter(|&n| n > limit)
}

#[unsafe(no_mangle)]
pub fn check(x: Result<u32, i32>, p: &mut i32) -> Result<u32, i32> {
    x.inspect_err(|err| *p = *err)
}

#[unsafe(no_mangle)]
pub fn pass(x: Result<u32, i32>, p: &mut u32) -> Result<u32, i32> {
    x.inspect(|&n| *p = n)
}
