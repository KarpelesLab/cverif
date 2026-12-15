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
pub fn move_in_arm(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let slot = if yes { Some(Guard { p, value: 1 }) } else { None };
    if let Some(mut guard) = slot {
        guard.value ^= *x;
        let _later = Guard { p, value: 2 };
    } else {
        *x ^= 3;
    }
    *x
}

#[unsafe(no_mangle)]
pub fn forget_in_arm(x: &mut u32, yes: bool, skip: bool) -> u32 {
    let p = x as *mut u32;
    let slot = if yes { Some(Guard { p, value: 4 }) } else { None };
    if let Some(guard) = slot {
        if skip { forget(guard); }
    }
    *x
}

#[unsafe(no_mangle)]
pub fn let_else(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let _early = Guard { p, value: 5 };
    let slot = if yes { Some(Guard { p, value: 6 }) } else { None };
    let Some(mut guard) = slot else { return *x ^ 7; };
    guard.value ^= *x;
    let _late = Guard { p, value: 8 };
    *x
}

#[unsafe(no_mangle)]
pub fn take_in_arm(x: &mut u32, yes: bool) -> bool {
    let p = x as *mut u32;
    let mut slot = if yes { Some(Guard { p, value: 9 }) } else { None };
    if let Some(guard) = slot.take() {
        drop(guard);
        slot = Some(Guard { p, value: *x ^ 10 });
    }
    slot.is_none()
}

#[unsafe(no_mangle)]
pub fn replace_then_bind(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let mut slot = if yes { Some(Guard { p, value: 11 }) } else { None };
    let Some(guard) = slot.replace(Guard { p, value: { *x ^= 12; *x } }) else { return *x; };
    drop(guard);
    *x
}

#[unsafe(no_mangle)]
pub fn reinsert(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let mut slot = if yes { Some(Guard { p, value: 13 }) } else { None };
    if let Some(mut guard) = slot {
        guard.value ^= 14;
        slot = Some(guard);
    } else {
        slot = Some(Guard { p, value: 15 });
    }
    drop(slot);
    *x
}

#[unsafe(no_mangle)]
pub fn checked_unwrap(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let slot = if yes { Some(Guard { p, value: 16 }) } else { None };
    if slot.is_some() {
        let mut guard = slot.unwrap();
        guard.value ^= 17;
    }
    *x
}

#[unsafe(no_mangle)]
pub fn take_unwrap(x: &mut u32) -> bool {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 18 });
    drop(slot.take().unwrap());
    slot.is_some()
}

#[unsafe(no_mangle)]
pub fn extract_in_loop(x: &mut u32) -> u32 {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 19 });
    for i in 0..3u32 {
        let Some(mut guard) = slot.take() else { break; };
        guard.value ^= i;
        if i == 1 { continue; }
        slot = Some(guard);
    }
    *x
}

#[repr(C)]
struct Pair {
    a: Guard,
    b: Guard,
}

#[unsafe(no_mangle)]
pub fn nested_owner(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let slot = if yes {
        Some(Pair { a: Guard { p, value: 20 }, b: Guard { p, value: 21 } })
    } else {
        None
    };
    if let Some(mut pair) = slot {
        pair.b.value ^= *x;
        return pair.a.value;
    }
    *x
}

#[unsafe(no_mangle)]
pub fn unwrap_into(x: &mut u32, skip: bool) -> u32 {
    let p = x as *mut u32;
    let slot = Some(Guard { p, value: 22 });
    let mut owner = Guard { p, value: 23 };
    owner = slot.unwrap();
    if skip { forget(owner); }
    *x
}

#[unsafe(no_mangle)]
pub fn test_tags(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let mut slot = if yes { Some(Guard { p, value: 24 }) } else { None };
    if let Some(_) = slot {
        *x ^= 25;
    }
    if let None = slot {
        slot = Some(Guard { p, value: 26 });
    }
    drop(slot.unwrap());
    *x
}

#[unsafe(no_mangle)]
pub fn while_take(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let mut slot = if yes { Some(Guard { p, value: 27 }) } else { None };
    while let Some(mut guard) = slot.take() {
        guard.value ^= *x;
        let _later = Guard { p, value: 28 };
    }
    *x
}

#[unsafe(no_mangle)]
pub fn while_reinsert(x: &mut u32, stop: bool) -> u32 {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 29 });
    let mut left = 2u32;
    while let Some(mut guard) = slot.take() {
        if left == 0 { break; }
        guard.value ^= left;
        left -= 1;
        if stop { continue; }
        slot = Some(guard);
    }
    *x
}
