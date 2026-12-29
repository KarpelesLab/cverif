//! `TryInto` is in the prelude from Rust 2021 on. Its `try_into` takes the
//! receiver as it is, so it is found before a method of the crate that
//! borrows the receiver. In Rust 2018 only the crate's own is in scope.
#![no_std]

#[repr(C)]
pub struct Reading(u32);

pub trait Scaled {
    fn try_into(&self) -> Result<u32, ()>;
}

impl Scaled for Reading {
    #[inline(always)]
    fn try_into(&self) -> Result<u32, ()> {
        Ok(self.0.wrapping_add(1))
    }
}

impl core::convert::TryFrom<Reading> for u32 {
    type Error = ();

    #[inline(always)]
    fn try_from(reading: Reading) -> Result<u32, ()> {
        Ok(reading.0.wrapping_add(100))
    }
}

#[unsafe(no_mangle)]
pub fn convert(x: u32) -> u32 {
    let reading = Reading(x);
    let scaled: Result<u32, ()> = reading.try_into();
    match scaled {
        Ok(value) => value,
        Err(()) => 0,
    }
}
