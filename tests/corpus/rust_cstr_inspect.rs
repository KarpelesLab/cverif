#![no_std]
#![no_main]
use core::ffi::{CStr, FromBytesWithNulError as Error};

#[unsafe(no_mangle)]
pub fn inspect_exact(bytes: &[u8; 3]) -> usize {
    let mut seen = 0;
    let result = CStr::from_bytes_with_nul(bytes).inspect(|s| seen += s.count_bytes() + 1);
    seen + match result {
        Ok(c) => c.to_bytes()[0] as usize,
        Err(Error::NotNulTerminated) => 17,
        Err(Error::InteriorNul { position }) => position,
    }
}

#[unsafe(no_mangle)]
pub fn inspect_prefix(bytes: &[u8; 3]) -> usize {
    let mut seen = 0;
    let result = CStr::from_bytes_until_nul(bytes).inspect(|&s| seen += s.count_bytes() + 1);
    seen + result.is_err() as usize * 17
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
