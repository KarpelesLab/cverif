#![no_std]
#![allow(unused_assignments, unused_variables)]

use core::mem::forget;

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

#[unsafe(no_mangle)]
pub fn at_exit(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let a: Option<Guard> = if yes { Some(Guard { p, value: 1 }) } else { None };
    let b = Guard { p, value: 2 };
    *x
}

#[unsafe(no_mangle)]
pub fn explicit(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let mut maybe: Option<Guard> = None;
    if yes {
        maybe = Some(Guard { p, value: 3 });
    }
    drop(maybe);
    *x
}

#[unsafe(no_mangle)]
pub fn skip(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let a = Some(Guard { p, value: 4 });
    if yes {
        forget(a);
    }
    *x
}

#[unsafe(no_mangle)]
pub fn replace(x: &mut u32, keep: bool) -> u32 {
    let p = x as *mut u32;
    let mut item = Some(Guard { p, value: 5 });
    item = if keep { Some(Guard { p, value: *x ^ 6 }) } else { None };
    *x
}

#[unsafe(no_mangle)]
pub fn reinit(x: &mut u32, skip: bool) -> u32 {
    let p = x as *mut u32;
    let mut g = Some(Guard { p, value: 7 });
    if skip {
        core::mem::forget(g);
    }
    g = Some(Guard { p, value: *x ^ 8 });
    core::mem::drop::<Option<Guard>>(g);
    *x
}

#[unsafe(no_mangle)]
pub fn transfer(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let guard = Guard { p, value: 9 };
    let v = if yes { Some::<Guard>(guard) } else { None::<Guard> };
    let other = Guard { p, value: 10 };
    let moved = v;
    *x
}

#[unsafe(no_mangle)]
pub fn clear(x: &mut u32, yes: bool) -> bool {
    let p = x as *mut u32;
    let mut g = Some(Guard { p, value: 11 });
    if yes { g = None; }
    g.is_none()
}

#[unsafe(no_mangle)]
pub fn temporary(x: &mut u32) -> u32 {
    let p = x as *mut u32;
    forget(Some(Guard { p, value: { *x ^= 12; *x } }));
    drop(Some(Guard { p, value: *x ^ 13 }));
    *x
}

#[unsafe(no_mangle)]
pub fn early(x: &mut u32, yes: bool, end: bool) -> u32 {
    let p = x as *mut u32;
    let v: Option<Guard> = if yes { Some(Guard { p, value: 14 }) } else { None };
    if end { return *x; }
    core::mem::drop(v);
    *x
}

#[unsafe(no_mangle)]
pub fn replace_from(x: &mut u32, yes: bool) -> bool {
    let p = x as *mut u32;
    let mut first = Some(Guard { p, value: 15 });
    let second = if yes { Option::<Guard>::Some(Guard { p, value: 16 }) } else { Option::<Guard>::None };
    first = second;
    first.is_some()
}

#[repr(C)]
struct Pair {
    a: Guard,
    b: Guard,
}

#[unsafe(no_mangle)]
pub fn nested(x: &mut u32, yes: bool) {
    let p = x as *mut u32;
    let pair: Option<Pair> = if yes {
        Some(Pair { a: Guard { p, value: 17 }, b: Guard { p, value: 18 } })
    } else {
        None
    };
}
