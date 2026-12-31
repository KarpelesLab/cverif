#![no_std]

mod table {
    pub const LOWER: &[u8; 16] = b"0123456789abcdef";
}

#[unsafe(no_mangle)]
pub fn digit(x: u8) -> u8 {
    table::LOWER[(x & 15) as usize]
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

#[unsafe(no_mangle)]
pub fn folded() -> u8 {
    const TABLE: &[u8] = b"A\0\xFF\n";
    const LETTER: u8 = table::LOWER[table::LOWER.len() - 1];
    const BYTE: u8 = TABLE[Label::TEXT.len() - 1];
    LETTER ^ BYTE
}
