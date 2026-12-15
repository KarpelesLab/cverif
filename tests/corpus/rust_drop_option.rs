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

#[unsafe(no_mangle)]
pub fn take_twice(x: &mut u32, yes: bool) -> bool {
    let p = x as *mut u32;
    let mut slot = if yes { Some(Guard { p, value: 19 }) } else { None };
    let first = slot.take();
    let second = slot.take();
    first.is_some() && second.is_none() && slot.is_none()
}

#[unsafe(no_mangle)]
pub fn take_forget(x: &mut u32, skip: bool) -> u32 {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 20 });
    if skip { forget(slot.take()); }
    *x
}

#[unsafe(no_mangle)]
pub fn exchange(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let mut slot = if yes { Some(Guard { p, value: 21 }) } else { None };
    let old = slot.replace(Guard { p, value: if slot.is_some() { *x ^ 22 } else { 23 } });
    drop(old);
    *x
}

#[unsafe(no_mangle)]
pub fn exchange_move(x: &mut u32, left: bool) -> u32 {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 24 });
    let a = Guard { p, value: 25 };
    let b = Guard { p, value: 26 };
    let before = slot.replace(if left { a } else { b });
    drop(slot);
    *x
}

#[unsafe(no_mangle)]
pub fn exchange_discard(x: &mut u32) -> u32 {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 27 });
    slot.replace(Guard { p, value: { *x ^= 28; *x } });
    let _ = slot.take();
    *x
}

#[unsafe(no_mangle)]
pub fn restore(x: &mut u32) -> u32 {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 29 });
    slot = slot.replace(Guard { p, value: *x ^ 30 });
    *x
}

#[unsafe(no_mangle)]
pub fn exchange_branch(x: &mut u32, clear: bool) -> bool {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 31 });
    let old = if clear { slot.take() } else { slot.replace(Guard { p, value: 32 }) };
    forget(old);
    slot.is_some()
}

#[unsafe(no_mangle)]
pub fn exchange_loop(x: &mut u32) -> u32 {
    let p = x as *mut u32;
    let mut slot = None;
    for i in 0..3u32 {
        drop(slot.replace(Guard { p, value: *x ^ i }));
    }
    *x
}

#[unsafe(no_mangle)]
pub fn take_nested(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let mut slot = Some(Pair { a: Guard { p, value: 33 }, b: Guard { p, value: 34 } });
    if yes { drop(slot.take()); }
    let _last = Guard { p, value: 35 };
    *x
}

#[unsafe(no_mangle)]
pub fn fill_empty(x: &mut u32) -> bool {
    let p = x as *mut u32;
    let mut slot = None;
    let old = slot.replace(Guard { p, value: 36 });
    old.is_none() && slot.is_some()
}
