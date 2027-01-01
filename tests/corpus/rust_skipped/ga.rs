#![no_std]
use core::alloc::{GlobalAlloc, Layout};

struct Bump;

unsafe impl GlobalAlloc for Bump {
    unsafe fn alloc(&self, _layout: Layout) -> *mut u8 {
        core::ptr::null_mut()
    }
    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {}
}

#[global_allocator]
static GLOBAL: Bump = Bump;

#[unsafe(no_mangle)]
pub extern "C" fn checksum(x: u32, y: u32) -> u32 {
    x.rotate_left(5) ^ y.wrapping_mul(3)
}

#[unsafe(no_mangle)]
pub extern "C" fn array_len() -> usize {
    let x = [1u8, 2, 3];
    x.len()
}
