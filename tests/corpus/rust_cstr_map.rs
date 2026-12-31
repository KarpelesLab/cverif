#![no_std]
#![no_main]
use core::ffi::{CStr, FromBytesWithNulError as Error};

#[unsafe(no_mangle)]
pub fn map_len(bytes: &[u8; 4]) -> usize {
    CStr::from_bytes_with_nul(bytes).map(|s| s.count_bytes()).unwrap_or(88)
}

#[unsafe(no_mangle)]
pub fn map_first(bytes: &[u8; 4]) -> usize {
    let first = CStr::from_bytes_with_nul(bytes).map(|s| s.to_bytes()[0]);
    match first {
        Ok(byte) => byte as usize,
        Err(Error::InteriorNul { position }) => position + 10,
        Err(Error::NotNulTerminated) => 19,
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
