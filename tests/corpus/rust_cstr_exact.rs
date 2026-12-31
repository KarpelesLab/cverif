#![no_std]
#![no_main]
use core::ffi::{CStr, FromBytesWithNulError as Error};

#[unsafe(no_mangle)]
pub fn exact(bytes: &[u8]) -> bool {
    bytes.len() <= 4 && CStr::from_bytes_with_nul(bytes).is_ok()
}

#[unsafe(no_mangle)]
pub fn fallback(bytes: &[u8; 3]) -> usize {
    let c = CStr::from_bytes_with_nul(bytes);
    c.unwrap_or(CStr::from_bytes_with_nul(b"n\0").unwrap()).count_bytes()
}

#[unsafe(no_mangle)]
pub fn classify(bytes: &[u8; 4]) -> usize {
    match core::ffi::CStr::from_bytes_with_nul(bytes) {
        Ok(s) => s.to_bytes_with_nul().len(),
        Err(Error::InteriorNul { position }) => position,
        Err(Error::NotNulTerminated) => 91,
    }
}

#[unsafe(no_mangle)]
pub fn inspect_error(bytes: &[u8; 3]) -> usize {
    match CStr::from_bytes_with_nul(bytes) {
        Ok(c) => c.to_bytes().len(),
        Err(e) => match e {
            Error::NotNulTerminated => 17,
            Error::InteriorNul { position: i } => i + 10,
        },
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
