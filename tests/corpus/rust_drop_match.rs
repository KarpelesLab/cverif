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
pub fn move_guard(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let slot = if yes { Some(Guard { p, value: 1 }) } else { None };
    match slot {
        Some(mut guard) => {
            guard.value ^= *x;
            let _late = Guard { p, value: 2 };
        }
        None => *x ^= 3,
    }
    *x
}

#[unsafe(no_mangle)]
pub fn reversed(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let slot = if yes { Some(Guard { p, value: 4 }) } else { None };
    match slot {
        None => return *x ^ 5,
        Some(guard) => forget(guard),
    }
    *x
}

#[unsafe(no_mangle)]
pub fn fallback(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let slot = if yes { Some(Guard { p, value: 6 }) } else { None };
    match slot {
        Some(guard) => drop(guard),
        _ => *x ^= 7,
    };
    *x
}

#[unsafe(no_mangle)]
pub fn borrowed_tag(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let slot = if yes { Some(Guard { p, value: 8 }) } else { None };
    match slot {
        Some(_) => *x ^= 9,
        None => (),
    }
    if slot.is_some() { *x ^= 10; }
    *x
}

#[unsafe(no_mangle)]
pub fn take_wild(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let mut slot = if yes { Some(Guard { p, value: 11 }) } else { None };
    match slot.take() {
        None => (),
        _ => { *x ^= 12; }
    }
    *x
}

#[unsafe(no_mangle)]
pub fn block_wild(x: &mut u32) -> u32 {
    let p = x as *mut u32;
    let slot = Some(Guard { p, value: 13 });
    match { slot } {
        _ => *x ^= 14,
    }
    *x
}

#[unsafe(no_mangle)]
pub fn replace(x: &mut u32, yes: bool) -> bool {
    let p = x as *mut u32;
    let mut slot = if yes { Some(Guard { p, value: 15 }) } else { None };
    match slot.replace(Guard { p, value: { *x ^= 16; *x } }) {
        Some(guard) => drop(guard),
        None => slot = None,
    }
    slot.is_some()
}

#[unsafe(no_mangle)]
pub fn whole_option(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let slot = if yes { Some(Guard { p, value: 17 }) } else { None };
    match slot {
        None => *x ^= 18,
        mut other => drop(other.take()),
    }
    *x
}

#[repr(C)]
struct Pair {
    a: Guard,
    b: Guard,
}

#[unsafe(no_mangle)]
pub fn nested(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let slot = if yes {
        Some(Pair { a: Guard { p, value: 19 }, b: Guard { p, value: 20 } })
    } else {
        None
    };
    match slot {
        Some(mut pair) => {
            pair.a.value ^= *x;
            return pair.b.value;
        }
        None => (),
    }
    *x
}

#[unsafe(no_mangle)]
pub fn tail(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let slot = if yes { Some(Guard { p, value: 21 }) } else { None };
    match slot {
        Some(guard) => *x ^ guard.value,
        None => 22,
    }
}

#[unsafe(no_mangle)]
pub fn in_loop(x: &mut u32) -> u32 {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 23 });
    for i in 0..3u32 {
        match slot.take() {
            Some(mut guard) => {
                guard.value ^= i;
                if i == 1 { continue; }
                slot = Some(guard);
            }
            None => break,
        }
    }
    *x
}

#[unsafe(no_mangle)]
pub fn reinsert(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let mut slot = if yes { Some(Guard { p, value: 24 }) } else { None };
    match slot {
        Some(mut guard) => {
            guard.value ^= 25;
            slot = Some(guard);
        }
        None => slot = Some(Guard { p, value: 26 }),
    }
    drop(slot);
    *x
}

#[unsafe(no_mangle)]
pub fn ordinary(x: &mut u32, yes: bool) -> u32 {
    let p = x as *mut u32;
    let _guard = Guard { p, value: 27 };
    match yes {
        true => *x,
        false => 28,
    }.rotate_left(2)
}
