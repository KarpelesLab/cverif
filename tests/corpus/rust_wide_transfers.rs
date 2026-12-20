#![no_std]

use core::ptr;

#[unsafe(no_mangle)]
pub unsafe fn replace(p: *mut u128, x: u128) -> u128 {
    unsafe { p.replace(x) }
}

#[unsafe(no_mangle)]
pub unsafe fn old_high(p: *mut i128, x: i128) -> i64 {
    unsafe { (ptr::replace(p, x) >> 64) as i64 }
}

#[unsafe(no_mangle)]
pub fn replace_ref(p: &mut i128, x: i128) -> i128 {
    core::mem::replace(p, x)
}

#[unsafe(no_mangle)]
pub unsafe fn exchange(p: *mut i128, q: *mut i128) {
    unsafe { p.swap(q) }
}

#[unsafe(no_mangle)]
pub fn exchange_ref(p: &mut u128, q: &mut u128) {
    core::mem::swap(p, q)
}

#[unsafe(no_mangle)]
pub unsafe fn separate(p: *mut u128, q: *mut u128) {
    unsafe { ptr::swap_nonoverlapping(p, q, 1) }
}

#[unsafe(no_mangle)]
pub unsafe fn fill(p: *mut i128, x: u8) {
    unsafe { p.write_bytes(x, 1) }
}

#[unsafe(no_mangle)]
pub unsafe fn copy(p: *mut u128, q: *const u128) {
    unsafe { ptr::copy(q, p, 1); }
}

#[unsafe(no_mangle)]
pub unsafe fn distinct(p: *mut u128, q: *const u128) {
    unsafe { q.copy_to_nonoverlapping(p, 1) }
}

#[unsafe(no_mangle)]
pub unsafe fn shift(p: *mut u64) {
    unsafe { p.add(1).cast::<u128>().copy_from(p.cast::<u128>(), 1) }
}

#[unsafe(no_mangle)]
pub unsafe fn once(p: *mut u128, x: u128) -> u32 {
    let mut n = 0u32;
    unsafe { p.add({ n += 1; 0 }).replace({ n += 1; x ^ (n as u128) }); }
    n
}

#[unsafe(no_mangle)]
pub unsafe fn address(p: *const i128) -> usize {
    unsafe { ptr::addr_of!(*p).addr() }
}

#[unsafe(no_mangle)]
pub fn raw_mut(p: *mut u128) -> usize {
    (&raw mut *p).addr()
}

#[unsafe(no_mangle)]
pub fn null(p: *mut u128) -> bool {
    ptr::null_mut::<u128>() == p
}

#[unsafe(no_mangle)]
pub fn make(n: usize) -> *mut i128 {
    ptr::without_provenance_mut::<i128>(n)
}
