//! A module under a condition that is not known: whether rustc compiled it
//! is not known either. An impl in it would hold for the whole crate, so
//! the crate is read only where the module adds nothing to the rest.
#![no_std]

pub struct Guard(pub *mut u32);

// No impl, no module in another file, and no macro but those of the
// standard library: with or without it, the rest of the crate is the same.
#[cfg(feature = "checks")]
mod checks {
    use super::*;

    #[derive(Clone, Copy)]
    pub struct Sample(pub u32);

    pub fn double(s: Sample) -> u32 {
        assert!(s.0 < 0x8000_0000);
        s.0.wrapping_mul(2)
    }

    #[test]
    fn doubles() {
        assert_eq!(double(Sample(2)), 4);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn held(p: *mut u32, x: u32) -> u32 {
    let _guard = Guard(p);
    x.wrapping_add(1)
}
