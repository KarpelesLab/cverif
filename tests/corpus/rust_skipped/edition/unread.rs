//! Rules an edition changes that are read in no edition: each function
//! here is another program in the edition before the change.
#![no_std]

#[repr(C)]
pub struct Guard {
    p: *mut u32,
    value: u32,
}

impl Drop for Guard {
    #[inline(always)]
    fn drop(&mut self) {
        unsafe { *self.p = (*self.p).wrapping_mul(3).wrapping_add(self.value) }
    }
}

macro_rules! pattern {
    ($p:pat) => {
        1
    };
    ($($t:tt)*) => {
        2
    };
}

/// A `pat` capture takes `1 | 2` from Rust 2021 on.
#[unsafe(no_mangle)]
pub fn alternatives(x: u32) -> u32 {
    x.wrapping_add(pattern!(1 | 2))
}

macro_rules! expression {
    ($e:expr) => {
        1
    };
    (_) => {
        2
    };
}

/// An `expr` capture takes `_` from Rust 2024 on.
#[unsafe(no_mangle)]
pub fn underscore(x: u32) -> u32 {
    x.wrapping_add(expression!(_))
}

/// A closure captures `first` whole before Rust 2021, and from then on
/// only what its body uses of it, which is nothing here.
#[unsafe(no_mangle)]
pub fn captured(x: &mut u32) -> u32 {
    let p = x as *mut u32;
    let first = Guard { p, value: 1 };
    let _second = Guard { p, value: 2 };
    let _closure = move || {
        let _ = first;
    };
    7
}

/// The value an `if let` takes apart is dropped before the `else` block
/// from Rust 2024 on, and after it before.
#[unsafe(no_mangle)]
pub fn scrutinee(x: &mut u32, c: u32) -> u32 {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 2 });
    if let None = slot.take() {
        *x = 9;
    } else {
        *x ^= c;
    }
    *x
}
