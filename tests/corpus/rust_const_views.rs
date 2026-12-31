#![no_std]

const BYTES: &[u8] = HEADER.as_bytes();
const HEADER: &str = text::NAME;
const TABLE: &[u8] = text::SIG;

mod text {
    pub const NAME: &str = "λOK";
    pub const SIG: &[u8; 4] = b"\xAA\x55\0\xFF";
}

#[unsafe(no_mangle)]
pub static MESSAGE: &[u8] = BYTES;
#[unsafe(no_mangle)]
pub static SIGNATURE: &[u8] = text::SIG;
#[unsafe(no_mangle)]
pub static NAME: &str = HEADER;

#[unsafe(no_mangle)]
pub fn lookup(i: usize) -> u8 {
    BYTES[i & 3] ^ TABLE[i & 3]
}

#[unsafe(no_mangle)]
pub fn first() -> u8 {
    const INITIAL: u8 = HEADER.as_bytes()[1];
    INITIAL
}
