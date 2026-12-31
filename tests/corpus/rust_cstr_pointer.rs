#![no_std]
#![no_main]
use core::ffi::{CStr, c_char};
#[unsafe(no_mangle)]
pub unsafe fn chars(input: *const c_char) -> usize {
    unsafe { CStr::from_ptr(input) }.count_bytes()
}
#[unsafe(no_mangle)]
pub unsafe fn size(input: *const i8) -> usize {
    let name = unsafe { CStr::from_ptr(input.cast()) };
    name.to_bytes_with_nul().len()
}
#[unsafe(no_mangle)]
pub unsafe fn twice(input: *const c_char) -> usize {
    let mut n = 0;
    let name = unsafe {
        CStr::from_ptr({
            n += 1;
            input
        })
    };
    name.count_bytes() + n * 2
}
#[unsafe(no_mangle)]
pub unsafe fn literal() -> usize {
    let p = c"hi".as_ptr();
    unsafe { CStr::from_ptr(p) }.to_bytes().len()
}
#[unsafe(no_mangle)]
pub unsafe fn optional(input: *const c_char) -> usize {
    if input.is_null() {
        return 19;
    }
    let name = unsafe { CStr::from_ptr(input) };
    name.count_bytes()
}
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
