#![no_std]
#![allow(unused_assignments, unused_variables)]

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
pub fn move_order(x: &mut u32, value: u32) {
    let p = x as *mut u32;
    let first = Guard { p, value };
    let _second = Guard { p, value: 2 };
    let mut last = first;
    last.value ^= 3;
}

#[unsafe(no_mangle)]
pub fn overwrite(x: &mut u32, value: u32) -> u32 {
    let p = x as *mut u32;
    let mut g = Guard { p, value };
    g = Guard { p, value: *x ^ g.value };
    g.value ^= 5;
    *x
}

#[unsafe(no_mangle)]
pub fn transfer(x: &mut u32, value: u32) -> u32 {
    let p = x as *mut u32;
    let mut left = Guard { p, value: 7 };
    let right = Guard { p, value };
    left = right;
    left.value ^= 8;
    *x
}

#[unsafe(no_mangle)]
pub fn conditional_move(x: &mut u32, value: u32, take: bool) -> u32 {
    let p = x as *mut u32;
    let first = Guard { p, value };
    let _next = Guard { p, value: 11 };
    if take {
        let mut moved = first;
        moved.value ^= 12;
    }
    *x
}

#[unsafe(no_mangle)]
pub fn early_move(x: &mut u32, value: u32, take: bool) -> u32 {
    let p = x as *mut u32;
    let mut source = Guard { p, value };
    let _other = Guard { p, value: 13 };
    if take {
        let mut destination = source;
        destination.value ^= 14;
        return *x;
    }
    source.value ^= 15;
    *x ^ 16
}

#[unsafe(no_mangle)]
pub fn reinitialize(x: &mut u32, value: u32, take: bool) -> u32 {
    let p = x as *mut u32;
    let mut a = Guard { p, value };
    let _b = Guard { p, value: 17 };
    if take {
        let mut inner = a;
        inner.value ^= 18;
    }
    a = Guard { p, value: *x ^ 19 };
    a.value ^= 20;
    *x
}

#[unsafe(no_mangle)]
pub fn choose(x: &mut u32, value: u32, left: bool) {
    let p = x as *mut u32;
    let a = Guard { p, value };
    let b = Guard { p, value: 21 };
    let mut selected = if left { a } else { b };
    selected.value ^= 22;
}

#[unsafe(no_mangle)]
pub fn move_loop(x: &mut u32) {
    let p = x as *mut u32;
    let _outer = Guard { p, value: 23 };
    for i in 0..3u32 {
        let guard = Guard { p, value: i };
        if i == 1 {
            let mut next = guard;
            next.value ^= 24;
            continue;
        }
        let mut last = guard;
        last.value ^= 25;
        if i == 2 { break; }
    }
}

#[unsafe(no_mangle)]
pub fn overwrite_loop(x: &mut u32, value: u32) {
    let p = x as *mut u32;
    let mut g = Guard { p, value };
    for i in 0..3u32 {
        g = Guard { p, value: *x ^ i };
    }
    g.value ^= 26;
}

#[unsafe(no_mangle)]
pub fn move_back(x: &mut u32, value: u32) {
    let p = x as *mut u32;
    let mut g = Guard { p, value };
    let mut second = g;
    second.value ^= 27;
    g = second;
    g.value ^= 28;
}
