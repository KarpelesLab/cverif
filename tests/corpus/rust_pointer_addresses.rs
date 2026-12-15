#![no_std]

use core::ptr::{addr_of, addr_of_mut as raw};

#[unsafe(no_mangle)]
pub fn tags(p: *const u32, tag: usize) -> *const u32 {
    p.map_addr(|addr| (addr & !3usize) | (tag & 3))
}

#[unsafe(no_mangle)]
pub fn offset(p: *mut u16, bytes: usize) -> *mut u16 {
    let adjust = move |n: usize| n.wrapping_add(bytes);
    p.map_addr(adjust)
}

#[unsafe(no_mangle)]
pub fn receiver(p: *mut u8, mut n: usize) -> usize {
    let mapped = {
        n = n.wrapping_add(3);
        p.wrapping_add(n)
    }
    .map_addr(move |a| a.wrapping_add(n));
    mapped.addr()
}

#[unsafe(no_mangle)]
pub fn ignored(p: *const u8, mut n: usize) -> usize {
    let _ = {
        n = n.wrapping_add(4);
        p
    }
    .map_addr(|_| {
        n = n.wrapping_mul(3);
        0
    });
    n
}

#[unsafe(no_mangle)]
pub fn boundary(p: *const u8) -> usize {
    p.align_offset(16)
}

#[unsafe(no_mangle)]
pub fn words(p: *mut u32) -> usize {
    p.align_offset(64)
}

#[unsafe(no_mangle)]
pub fn three(p: *const [u8; 3]) -> usize {
    p.align_offset(32)
}

#[unsafe(no_mangle)]
pub fn six(p: *const [u16; 3]) -> usize {
    p.align_offset(8)
}

#[unsafe(no_mangle)]
pub fn small(p: *const u64) -> usize {
    p.align_offset(4)
}

#[unsafe(no_mangle)]
pub fn dynamic(p: *const u8, a: usize) -> usize {
    if a.is_power_of_two() { p.align_offset(a) } else { 7 }
}

#[unsafe(no_mangle)]
pub fn fields(p: &[u32; 4]) -> *const u32 {
    addr_of!(p[2])
}

#[unsafe(no_mangle)]
pub fn stores(p: &mut [u16; 4], v: u16) {
    unsafe { raw!(p[3]).write(v) }
}

#[unsafe(no_mangle)]
pub fn place(p: *const u32, n: usize) -> *const u32 {
    core::ptr::addr_of!(*p.wrapping_add(n))
}

#[unsafe(no_mangle)]
pub fn order(p: *const u8, mut n: usize) -> usize {
    let offset = {
        n = n.wrapping_add(5);
        p.wrapping_add(n)
    }
    .align_offset({
        n = n.wrapping_mul(7);
        8
    });
    n ^ offset
}

#[unsafe(no_mangle)]
pub fn once(p: *mut [u8; 4], mut i: usize) -> usize {
    let ptr = core::ptr::addr_of_mut!(*p.wrapping_add({
        i = i.wrapping_add(11);
        i
    }));
    ptr.addr() ^ i
}

#[unsafe(no_mangle)]
pub fn null() -> usize {
    core::ptr::null::<u32>().map_addr(|addr| addr | 12).addr()
}
