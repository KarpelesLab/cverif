#![no_std]
#![no_main]
use core::ffi::{CStr, c_char};
#[unsafe(no_mangle)]
pub unsafe fn direct<'a>(p: *const c_char) -> &'a CStr {
    unsafe { CStr::from_ptr(p) }
}
#[unsafe(no_mangle)]
pub unsafe fn optional<'a>(p: *const c_char) -> Option<&'a CStr> {
    if p.is_null() {
        None
    } else {
        Some(unsafe { CStr::from_ptr(p) })
    }
}
#[unsafe(no_mangle)]
pub fn literal() -> &'static core::ffi::CStr {
    c"cat"
}
#[unsafe(no_mangle)]
pub fn found(input: &[u8; 3]) -> Option<&CStr> {
    CStr::from_bytes_until_nul(input).ok()
}
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
