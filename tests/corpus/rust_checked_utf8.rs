#![no_std]
#![no_main]

use core::str::from_utf8;

#[unsafe(no_mangle)]
pub fn inspect(bytes: &[u8; 4]) -> usize {
    match from_utf8(bytes) {
        Ok(s) => s.len(),
        Err(e) => 16 + (e.valid_up_to() << 2) + e.error_len().unwrap_or(0),
    }
}

#[unsafe(no_mangle)]
pub fn text(bytes: &[u8; 2]) -> Option<&str> {
    from_utf8(bytes).ok()
}

#[unsafe(no_mangle)]
pub fn short(bytes: &[u8]) -> bool {
    bytes.len() <= 2 && from_utf8(bytes).is_ok()
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}

#[unsafe(no_mangle)]
pub fn upper(bytes: &mut [u8; 2]) -> usize {
    match core::str::from_utf8_mut(bytes) {
        Ok(s) => {
            s.make_ascii_uppercase();
            s.len()
        }
        Err(e) => e.valid_up_to(),
    }
}

// The length has no upper bound beyond the usual Rust slice rules.
#[unsafe(no_mangle)]
pub fn invalid_prefix(bytes: &[u8]) -> usize {
    if bytes.len() < 3 || bytes[0] != b'a' || bytes[1] != 0xf0 || bytes[2] != 0x8f {
        return 0;
    }
    match from_utf8(bytes) {
        Ok(_) => 1,
        Err(e) => e.valid_up_to() + e.error_len().unwrap_or(0),
    }
}
