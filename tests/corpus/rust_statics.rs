#![no_std]

const SCALE: u32 = 7;

#[unsafe(no_mangle)]
pub static ANSWER: u32 = SCALE * 6;

#[unsafe(export_name = "ticks")]
pub static mut COUNTER: u32 = 0x1234_5678;

#[unsafe(no_mangle)]
pub static mut BUFFER: [u16; 4] = [0x1133; 4];

#[unsafe(no_mangle)]
pub static BORROWED: &u32 = &ANSWER;

#[unsafe(no_mangle)]
pub static VIEW: &[u16] = &WORDS;

#[unsafe(no_mangle)]
pub static WORDS: [u16; 4] = [1, 3, 8, 1234];

pub mod bar {
    pub static mut TOTAL: u32 = 11;
    pub static TABLE: [u32; 4] = [2, 5, 11, 17];

    #[unsafe(no_mangle)]
    pub fn from_private(i: usize) -> u32 {
        TABLE[i & 3]
    }
}

#[unsafe(no_mangle)]
pub fn read_const() -> u32 {
    ANSWER
}

#[unsafe(no_mangle)]
pub fn read_indirect() -> u32 {
    *BORROWED ^ 1
}

#[unsafe(no_mangle)]
pub fn read_view(i: usize) -> u32 {
    VIEW[i & 3] as u32
}

#[unsafe(no_mangle)]
pub fn static_index(i: usize) -> u32 {
    WORDS[i & 3] as u32 ^ 0x3a
}

#[unsafe(no_mangle)]
pub fn table_address() -> &'static [u16; 4] {
    &WORDS
}

#[unsafe(no_mangle)]
pub unsafe fn reset(v: u32) {
    unsafe { COUNTER = v; }
}

#[unsafe(no_mangle)]
pub unsafe fn count() -> u32 {
    unsafe { COUNTER }
}

#[unsafe(no_mangle)]
pub unsafe fn update(v: u32) -> u32 {
    unsafe {
        COUNTER ^= v;
        COUNTER
    }
}

#[unsafe(no_mangle)]
pub unsafe fn record(i: usize, v: u32) {
    unsafe { BUFFER[i & 3] = v as u16; }
}

#[unsafe(no_mangle)]
pub unsafe fn bump() -> u32 {
    unsafe {
        crate::bar::TOTAL = crate::bar::TOTAL.wrapping_add(1);
        crate::bar::TOTAL
    }
}

#[unsafe(no_mangle)]
pub unsafe fn register(v: u32) -> u32 {
    let p = &raw mut COUNTER;
    unsafe {
        let old = p.read_volatile();
        p.write_volatile(v);
        old
    }
}

#[unsafe(no_mangle)]
pub unsafe fn get_address() -> *const u32 {
    &raw const COUNTER
}

#[unsafe(no_mangle)]
pub static TEXT: &str = "café";

#[unsafe(no_mangle)]
pub static BYTES: &[u8] = br#"aBcD"#;

#[unsafe(no_mangle)]
pub static FIXED: &[u8; 4] = b"\x80Hi\0";

#[unsafe(no_mangle)]
pub static COPY: [u8; 4] = *b"RUST";

#[unsafe(no_mangle)]
pub fn static_str() -> u32 {
    (TEXT.as_bytes()[4] as u32) ^ (TEXT.len() as u32)
}

#[unsafe(no_mangle)]
pub fn static_bytes(i: usize) -> u32 {
    BYTES[i & 3] as u32
}

#[unsafe(no_mangle)]
pub fn static_fixed(i: usize) -> u32 {
    FIXED[i & 3] as u32
}

#[unsafe(no_mangle)]
pub fn static_copy(i: usize) -> u32 {
    COPY[i & 3] as u32
}
