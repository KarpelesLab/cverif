#![no_std]

mod table {
    pub const LOWER: &[u8; 16] = b"0123456789abcdef";
}
use table::LOWER;

#[unsafe(no_mangle)]
pub fn digit(x: u8) -> u8 {
    LOWER[(x & 15) as usize]
}

#[unsafe(no_mangle)]
pub fn escaped(x: usize) -> u8 {
    const BYTES: &'static [u8] = b"A\0\xFF\n";
    BYTES[x & 3]
}

struct Label;
impl Label {
    const TEXT: &'static str = "μs";
}

#[unsafe(no_mangle)]
pub fn label(x: usize) -> u8 {
    Label::TEXT.as_bytes()[x & 1]
}
