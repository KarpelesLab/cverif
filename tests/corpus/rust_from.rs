#![no_std]
use core::convert::{From as Widen, Into as Convert};

#[unsafe(no_mangle)]
pub fn up(x: Result<u8, u8>) -> Result<u32, u32> {
    Ok(x?.into())
}

#[unsafe(no_mangle)]
pub fn sign(x: Result<i16, i16>) -> Result<i32, i32> {
    Ok(i32::from(x?) ^ 13)
}

#[unsafe(no_mangle)]
pub fn unsigned_error(x: Result<u8, u8>) -> Result<u16, i16> {
    let y = x?;
    Ok(u16::from(y) ^ 77)
}

#[unsafe(no_mangle)]
pub fn extended(x: i16) -> i64 {
    i64::from(x)
}

#[unsafe(no_mangle)]
pub fn alias(x: u8) -> u32 {
    Widen::from(x)
}

#[unsafe(no_mangle)]
pub fn by_trait(x: u16) -> i32 {
    <u16 as Convert<i32>>::into(x)
}

#[unsafe(no_mangle)]
pub fn by_target(x: i8) -> i32 {
    <i32 as Widen<i8>>::from(x)
}

#[unsafe(no_mangle)]
pub fn specified(x: u8, y: bool) -> u32 {
    Convert::<u32>::into(x) ^ u32::from(y)
}

#[unsafe(no_mangle)]
pub fn character(x: u8) -> char {
    char::from(x)
}

#[unsafe(no_mangle)]
pub fn code_point(x: char) -> u32 {
    x.into()
}

#[unsafe(no_mangle)]
pub fn mapped(x: Option<u16>) -> Option<u32> {
    x.map(u32::from)
}

#[unsafe(no_mangle)]
pub fn mapped_error(x: Result<(), i8>) -> Result<(), i32> {
    x.map_err(i32::from)
}

#[unsafe(no_mangle)]
pub fn wide(x: i64) -> i128 {
    i128::from(x)
}

#[unsafe(no_mangle)]
pub fn once(mut x: u8) -> u32 {
    let a: u32 = {
        x ^= 23;
        x
    }
    .into();
    a + u32::from(x)
}
