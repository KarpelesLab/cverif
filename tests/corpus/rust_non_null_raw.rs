#![no_std]
use core::ptr::NonNull as Pointer;

#[unsafe(no_mangle)]
pub extern "C" fn f(len: usize, p: *const u8) -> *const u8 {
    let buf = if len == 0 && p.is_null() {
        core::ptr::NonNull::dangling().as_ptr()
    } else {
        p
    };
    buf
}

#[unsafe(no_mangle)]
pub extern "C" fn mutable(len: usize, p: *mut u8) -> *mut u8 {
    if len != 0 { p } else { Pointer::dangling().as_ptr() }
}

#[unsafe(no_mangle)]
pub extern "C" fn aligned() -> *mut u32 {
    let address = Pointer::dangling().as_ptr();
    address
}

#[unsafe(no_mangle)]
pub fn from_address(address: core::num::NonZeroUsize) -> *mut u16 {
    Pointer::without_provenance(address).as_ptr()
}

#[unsafe(no_mangle)]
pub fn optional() -> Option<*mut u64> {
    Some(Pointer::dangling().as_ptr())
}
