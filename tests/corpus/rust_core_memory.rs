#![no_std]
use core::ptr::{read_volatile, write_volatile as set_word};

#[unsafe(no_mangle)]
pub unsafe fn via_alias(p: *mut u32) {
    unsafe {
        let x = read_volatile(p);
        set_word(p, x ^ 0x12);
    }
}

#[unsafe(no_mangle)]
pub unsafe fn addressed(p: *mut u16, value: u32) {
    unsafe { core::ptr::write_volatile(p, value as u16) }
}

#[unsafe(no_mangle)]
pub unsafe fn via_slice(p: *const u32, n: usize, i: usize) -> u32 {
    let a = unsafe { core::slice::from_raw_parts(p, n) };
    if i < n { a[i] } else { 19 }
}

#[unsafe(no_mangle)]
pub unsafe fn via_mut_slice(p: *mut u32, n: usize, v: u32) {
    let a = unsafe { core::slice::from_raw_parts_mut(p, n) };
    if n > 0 { a[0] = v; }
}

pub mod inner {
    use core::ptr as memory;

    #[unsafe(no_mangle)]
    pub unsafe fn inner_copy(p: *const u8, q: *mut u8) {
        unsafe {
            let word = memory::read_unaligned(p.cast::<u32>());
            memory::write_unaligned(q.cast::<u32>(), word);
        }
    }
}
