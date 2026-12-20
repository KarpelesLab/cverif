#![no_std]
#![allow(unused_assignments, unused_variables, path_statements)]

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
pub fn nested(x: &mut u32) -> u32 {
    let p = x as *mut u32;
    let out = {
        let a = Guard { p, value: 1 };
        let g = {
            let b = Guard { p, value: 2 };
            Guard { p, value: *x ^ 3 }
        };
        let c = Guard { p, value: 4 };
        g
    };
    *x ^ out.value
}

#[unsafe(no_mangle)]
pub fn selected(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let old = Guard { p, value: 5 };
    let next = if yes {
        let a = Guard { p, value: 6 };
        old
    } else {
        let b = Guard { p, value: 7 };
        Guard { p, value: 8 }
    };
    *x ^= 9;
    drop(next);
    *x
}

#[unsafe(no_mangle)]
pub fn replace(x: &mut u32) -> u32 {
    let p = x as *mut u32;
    let mut old = Guard { p, value: 10 };
    old = {
        let a = Guard { p, value: 11 };
        Guard { p, value: old.value ^ *x }
    };
    *x
}

#[unsafe(no_mangle)]
pub fn optional(x: &mut u32, skip: bool) -> u32 {
    let p = x as *mut u32;
    let next = {
        let mut slot = Some(Guard { p, value: 12 });
        let a = Guard { p, value: 13 };
        slot.replace(Guard { p, value: 14 })
    };
    if skip {
        forget(next);
    }
    *x
}

#[unsafe(no_mangle)]
pub fn suppress(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    forget({
        let a = Guard { p, value: 15 };
        let b = Guard { p, value: 16 };
        if yes { a } else { b }
    });
    *x
}

#[unsafe(no_mangle)]
pub fn temporary(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let g = Guard { p, value: 17 };
    let _ = { g };
    *x ^= 18;
    let _ = {
        let a = Guard { p, value: 19 };
        let b = Guard { p, value: 20 };
        if yes { b } else { a }
    };
    *x
}

#[unsafe(no_mangle)]
pub fn iteration(x: &mut u32) -> u32 {
    let p = x as *mut u32;
    let mut hold = Guard { p, value: 21 };
    for i in 0..2u32 {
        hold = {
            let a = Guard { p, value: 22 };
            let mut b = Guard { p, value: i };
            b.value ^= *x;
            b
        };
    }
    *x
}

#[repr(C)]
struct Pair {
    a: Guard,
    b: Guard,
}

#[unsafe(no_mangle)]
pub fn fields(x: &mut u32) -> u32 {
    let p = x as *mut u32;
    let pair = Pair {
        a: {
            let left = Guard { p, value: 23 };
            Guard { p, value: *x }
        },
        b: {
            let right = Guard { p, value: 24 };
            Guard { p, value: *x }
        },
    };
    *x
}

#[unsafe(no_mangle)]
pub fn outer(x: &mut u32, change: bool) -> u32 {
    let p = x as *mut u32;
    let mut old = Guard { p, value: 25 };
    let out = {
        let inner = Guard { p, value: 26 };
        if change {
            drop(old);
        }
        old = Guard { p, value: *x };
        old
    };
    *x
}

#[unsafe(no_mangle)]
pub fn array(x: &mut u32) -> u32 {
    let p = x as *mut u32;
    let a = {
        let inner = Guard { p, value: 27 };
        [Guard { p, value: 28 }, Guard { p, value: *x }]
    };
    drop(a);
    *x
}

#[unsafe(no_mangle)]
pub fn discarded(x: &mut u32) -> u32 {
    let p = x as *mut u32;
    let outside = Guard { p, value: 29 };
    {
        let first = Guard { p, value: 30 };
        let last = Guard { p, value: 31 };
        outside
    };
    *x ^= 32;
    let inside = Guard { p, value: 51 };
    {
        let before = Guard { p, value: 52 };
        inside;
    };
    *x
}

#[unsafe(no_mangle)]
pub fn discarded_option(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let mut slot = if yes { Some(Guard { p, value: 33 }) } else { None };
    {
        let local = Guard { p, value: 34 };
        slot.replace(Guard { p, value: 35 })
    };
    *x
}

#[unsafe(no_mangle)]
pub fn discarded_binding(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let slot = if yes { Some(Guard { p, value: 36 }) } else { None };
    match slot {
        Some(bound) => {
            let late = Guard { p, value: 37 };
            Guard { p, value: *x ^ 38 }
        }
        None => Guard { p, value: 39 },
    };
    *x
}

#[unsafe(no_mangle)]
pub fn discarded_payload(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let mut slot = if yes { Some(Guard { p, value: 40 }) } else { None };
    match slot.take() {
        Some(payload) => {
            let later = Guard { p, value: 41 };
            Some(payload)
        }
        None => Some(Guard { p, value: 42 }),
    };
    *x
}

#[unsafe(no_mangle)]
pub fn discarded_wildcard(x: &mut u32) -> u32 {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 43 });
    match slot.take() {
        Some(_) => {
            let later = Guard { p, value: 44 };
            Guard { p, value: 45 }
        }
        None => Guard { p, value: 46 },
    };
    *x
}

#[unsafe(no_mangle)]
pub fn discarded_condition(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let mut slot = if yes { Some(Guard { p, value: 47 }) } else { None };
    if let Some(guard) = slot.take() {
        let local = Guard { p, value: 48 };
        Guard { p, value: *x ^ 49 }
    } else {
        Guard { p, value: 50 }
    };
    *x
}
