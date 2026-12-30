//! Macros that are still in the text of a function once expansion is over.
//! What such a macro makes is not read, and an item of a block reaches as
//! far as rustc lets it: an impl written there holds for the whole crate.
//! So the crate is read only where each macro that stays adds no item.
#![no_std]

pub struct Guard(pub *mut u32);

#[repr(C)]
pub struct Pair {
    pub low: u16,
    pub high: u32,
}

// No function of the crate implements Drop for `Guard`, and no macro that
// stays could: letting one go stores nothing.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn held(p: *mut u32, x: u32) -> u32 {
    let _guard = Guard(p);
    x.wrapping_add(1)
}

pub fn other() {}

// The macros of the standard library that the front end reads, by the
// names the prelude gives them, by their paths, and by an import of the
// block.
#[unsafe(no_mangle)]
pub extern "C" fn standard(x: u32) -> u32 {
    use core::mem::offset_of as at;
    let mut y = x.wrapping_mul(2);
    assert!(y == x.wrapping_add(x));
    assert!(matches!(y & 1, 0));
    if core::matches!(x, 3 | 5) {
        y ^= at!(Pair, high) as u32;
    }
    y.wrapping_add(core::mem::offset_of!(Pair, high) as u32)
}

// Attributes inside a function that are no macros: built in, or a derive
// of the standard library on a type of the block.
#[unsafe(no_mangle)]
pub extern "C" fn decorated(x: u32) -> u32 {
    #[derive(Clone, Copy)]
    struct Local(u32);
    #[inline(always)]
    fn double(v: Local) -> u32 {
        v.0.wrapping_mul(2)
    }
    #[allow(unused_mut)]
    let mut y = double(Local(x));
    y ^= 5;
    y
}

macro_rules! kind {
    ($t:ty) => {
        1u32
    };
    ($($t:tt)*) => {
        2u32
    };
}

// The meaning of `gen` depends on the edition, so the invocation stays.
// Its definition is in hand: nothing in it, and nothing in the arguments,
// is what an item that reaches outside the block is written with.
#[unsafe(no_mangle)]
pub extern "C" fn undecided(x: u32) -> u32 {
    x ^ kind!(gen)
}

// This definition takes its operand from the call and captures no local
// from the definition site. Its invocation can be verified directly.
#[unsafe(no_mangle)]
pub extern "C" fn defined_in_block(x: u32) -> u32 {
    macro_rules! plus {
        ($v:expr) => {
            $v.wrapping_add(9)
        };
    }
    plus!(x)
}

// A standard macro whose value the front end does not model leaves its
// function out, alone.
#[unsafe(no_mangle)]
pub extern "C" fn described(x: u32) -> u32 {
    x.wrapping_add(stringify!(a b c).len() as u32)
}

// This macro does capture an outer local. A fresh lookup at the call
// would wrongly add 11. The function stays unsupported.
#[unsafe(no_mangle)]
pub extern "C" fn captures_local(x: u32) -> u32 {
    let n = 5u32;
    macro_rules! plus {
        ($v:expr) => { $v.wrapping_add(n) };
    }
    let n = 11u32;
    plus!(x) ^ n
}

// An invocation in the expansion is checked even when its containing
// function cannot be verified. It calls a standard macro here.
pub fn log_if(x: u32) {
    macro_rules! log {
        ($n:ident) => {
            if $n != 0 {
                assert!($n > 0, "{}", stringify!($n));
            }
        };
    }
    log!(x);
}
