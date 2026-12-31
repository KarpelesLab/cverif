#![no_std]
#![no_main]
use core::ffi::CStr;

#[unsafe(no_mangle)]
pub fn first(bytes: &[u8; 4]) -> usize {
    match CStr::from_bytes_until_nul(bytes) {
        Ok(c) => c.to_bytes().len(),
        Err(_) => 77,
    }
}
#[unsafe(no_mangle)]
pub fn title(bytes: &[u8; 3]) -> usize {
    match core::ffi::CStr::from_bytes_until_nul(bytes) {
        Ok(c) => match c.to_str() {
            Ok(s) => s.len(),
            Err(_) => 4,
        },
        Err(_) => 3,
    }
}
#[unsafe(no_mangle)]
pub fn prefix(bytes: &[u8]) -> bool {
    bytes.len() <= 3 && CStr::from_bytes_until_nul(bytes).is_ok()
}
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
