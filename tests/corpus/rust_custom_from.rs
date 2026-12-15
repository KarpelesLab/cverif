#![no_std]
use core::convert::From as Make;
#[repr(transparent)]
pub struct Word(u32);
impl Make<u8> for Word {
    #[inline(always)]
    fn from(v: u8) -> Self {
        Self(u32::from(v) ^ 32)
    }
}
impl From<u16> for Word {
    #[inline(always)]
    fn from(v: u16) -> Self {
        Self(u32::from(v) ^ 99)
    }
}
#[repr(transparent)]
pub struct Small(u8);
impl From<Small> for Word {
    #[inline(always)]
    fn from(v: Small) -> Self {
        Self(u32::from(v.0) ^ 73)
    }
}
#[unsafe(no_mangle)]
pub fn direct(x: u8) -> u32 {
    Word::from(x).0
}
#[unsafe(no_mangle)]
pub fn call(x: u16) -> Word {
    x.into()
}
#[unsafe(no_mangle)]
pub fn bytype(x: u16) -> u32 {
    <Word as Make<u16>>::from(x).0
}
#[unsafe(no_mangle)]
pub fn custom(x: u8) -> Word {
    Small(x).into()
}
#[unsafe(no_mangle)]
pub fn explicit(x: u8) -> Word {
    From::from(Small(x))
}
pub struct A;
pub struct B;
impl From<A> for B {
    fn from(_: A) -> Self {
        Self
    }
}
#[unsafe(no_mangle)]
pub fn wrapped(x: Result<u32, A>) -> Result<u32, B> {
    Ok(x? ^ 3)
}
impl From<u8> for B {
    fn from(_: u8) -> Self {
        B
    }
}
#[unsafe(no_mangle)]
pub fn erase(x: Result<u8, u8>) -> Result<u32, B> {
    Ok(u32::from(x?) ^ 14)
}
