#![no_std]

use core::num::{NonZero, NonZeroI8, NonZeroI16, NonZeroU8, NonZeroU16, NonZeroU32, NonZeroU64};
use core::task::Poll;

pub struct Missing;

#[unsafe(no_mangle)]
pub fn make(x: u32) -> Result<NonZeroU32, Missing> {
    NonZeroU32::new(x).ok_or(Missing)
}

#[unsafe(no_mangle)]
pub fn take(x: Result<NonZeroI8, ()>) -> i8 {
    match x {
        Ok(n) => n.get(),
        Err(()) => 13,
    }
}

#[unsafe(no_mangle)]
pub fn error(x: Result<(), NonZero<u16>>) -> u16 {
    x.err().map_or(15, |n| n.get())
}

#[unsafe(no_mangle)]
pub fn fail(x: NonZeroU64, fail: bool) -> Result<(), NonZeroU64> {
    if fail { Err(x) } else { Ok(()) }
}

#[unsafe(no_mangle)]
pub fn reverse(x: Result<NonZeroI16, ()>) -> Result<(), NonZeroI16> {
    match x {
        Ok(n) => Err(n),
        Err(()) => Ok(()),
    }
}

#[unsafe(no_mangle)]
pub fn unpack(x: Result<NonZeroU8, NonZeroU16>) -> u16 {
    match x {
        Ok(n) => u16::from(n.get()),
        Err(e) => e.get() ^ 73,
    }
}

#[unsafe(no_mangle)]
pub fn fallback(x: Result<NonZeroU32, u32>) -> u32 {
    match x {
        Ok(n) => n.get() ^ 42,
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub fn tag(x: Result<NonZeroU8, NonZeroI8>) -> i8 {
    x.map_or_else(|e| e.get(), |n| n.get() as i8 ^ 8)
}

#[unsafe(no_mangle)]
pub fn handle(x: Poll<NonZero<u32>>) -> u32 {
    match x {
        Poll::Pending => 19,
        Poll::Ready(n) => n.get(),
    }
}

#[unsafe(no_mangle)]
pub fn wait(x: NonZeroU8, live: bool) -> Poll<NonZeroU8> {
    if live { Poll::Ready(x) } else { Poll::Pending }
}

#[unsafe(no_mangle)]
pub fn next(x: Result<u32, NonZeroU16>) -> Result<u32, NonZeroU16> {
    Ok(x? ^ 7)
}
