#![no_std]
#![allow(dropping_references, dropping_copy_types, unused_assignments, unused_variables)]

use core::mem::{drop as release, forget as leak};

#[repr(C)]
struct Guard {
    p: *mut u32,
    value: u32,
}

impl Drop for Guard {
    #[inline(always)]
    fn drop(&mut self) {
        unsafe { *self.p = (*self.p).rotate_left(1) ^ self.value; }
    }
}

#[repr(C)]
struct Pair {
    first: Guard,
    second: Guard,
}

#[unsafe(no_mangle)]
pub fn explicit(x: &mut u32, value: u32) -> u32 {
    let p = x as *mut u32;
    let g = Guard { p, value };
    let _other = Guard { p, value: 2 };
    drop(g);
    *x
}

#[unsafe(no_mangle)]
pub fn one_path(x: &mut u32, value: u32, skip: bool) -> u32 {
    let p = x as *mut u32;
    let a = Guard { p, value };
    let b = Guard { p, value: 3 };
    if skip {
        core::mem::forget(a);
        core::mem::drop::<Guard>(b,);
    }
    *x
}

#[unsafe(no_mangle)]
pub fn reuse(x: &mut u32, value: u32, skip: bool) -> u32 {
    let p = x as *mut u32;
    let mut g = Guard { p, value };
    if skip {
        use core::mem::forget as drop;
        drop(g);
    }
    g = Guard { p, value: *x ^ 4 };
    drop(g);
    *x
}

#[unsafe(no_mangle)]
pub fn explicit_pair(x: &mut u32, value: u32, skip: bool) -> u32 {
    let p = x as *mut u32;
    let pair = Pair { first: Guard { p, value }, second: Guard { p, value: 5 } };
    if skip {
        leak(pair);
        return *x;
    }
    release(pair);
    *x ^ 6
}

#[unsafe(no_mangle)]
pub fn temporary(x: &mut u32) -> u32 {
    let p = x as *mut u32;
    leak(Guard { p, value: { *x ^= 7; *x } });
    drop(Guard { p, value: *x ^ 8 });
    *x
}

#[unsafe(no_mangle)]
pub fn selection(x: &mut u32, value: u32, left: bool) -> u32 {
    let p = x as *mut u32;
    let a = Guard { p, value };
    let b = Guard { p, value: 9 };
    drop(if left { a } else { b });
    *x
}

#[unsafe(no_mangle)]
pub fn borrowed(x: &mut u32, value: u32) -> u32 {
    let p = x as *mut u32;
    let mut g = Guard { p, value };
    drop(&g);
    g.value ^= 10;
    drop({ *x ^= 11; *x });
    *x
}

mod shadow {
    #[inline(always)]
    fn drop(x: &mut u32) { *x ^= 12; }

    #[unsafe(no_mangle)]
    pub fn shadowed(x: &mut u32) {
        drop(x);
    }
}

#[unsafe(no_mangle)]
pub fn local(value: u32) -> u32 {
    let drop = |n: u32| n ^ 13;
    drop(value)
}
