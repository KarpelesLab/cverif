#![no_std]

#[repr(u8)]
pub enum Word {
    Empty,
    Number(u32),
}

#[unsafe(no_mangle)]
pub fn native_word(v: Word, x: u32) -> Word {
    match v {
        Word::Empty => Word::Number(x),
        Word::Number(n) => Word::Number(n ^ x),
    }
}

#[unsafe(no_mangle)]
pub fn word_on_stack(a: u32, b: u32, c: u32, v: Word) -> u32 {
    match v {
        Word::Empty => a ^ b,
        Word::Number(n) => c ^ n,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn c_word(x: u32, v: Word) -> Word {
    match v {
        Word::Empty => Word::Number(x),
        Word::Number(n) => Word::Number(n.wrapping_add(x)),
    }
}

#[repr(i8)]
pub enum Byte {
    Flag(bool) = -7,
    Number(u8) = 15,
    Empty,
}

#[unsafe(no_mangle)]
pub fn native_byte(v: Byte) -> u8 {
    match v {
        Byte::Flag(b) => b as u8,
        Byte::Number(n) => n,
        Byte::Empty => 11,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn c_byte(v: Byte, x: u8) -> Byte {
    match v {
        Byte::Number(n) => Byte::Number(n ^ x),
        _ => Byte::Empty,
    }
}

#[repr(u8)]
pub enum Triple {
    Empty,
    Values(u8, u8),
}

#[unsafe(no_mangle)]
pub fn reverse_three(v: Triple) -> Triple {
    match v {
        Triple::Empty => Triple::Empty,
        Triple::Values(a, b) => Triple::Values(b, a),
    }
}

#[repr(C, u8)]
pub enum Shared {
    Byte(u8),
    Header { count: u16, value: u32 },
    Empty,
}

#[unsafe(no_mangle)]
pub fn native_shared(v: Shared) -> Shared {
    match v {
        Shared::Byte(b) => Shared::Byte(b ^ 2),
        Shared::Header { count, value } => Shared::Header { count, value: value ^ 7 },
        Shared::Empty => Shared::Empty,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn c_shared(a: u32, b: u32, v: Shared) -> u32 {
    match v {
        Shared::Byte(n) => n as u32 ^ a,
        Shared::Header { count, value } => count as u32 ^ value ^ b,
        Shared::Empty => 0,
    }
}

#[repr(u16)]
pub enum Wide {
    Number(u64) = 511,
    Empty,
}

#[unsafe(no_mangle)]
pub fn native_wide(x: u32, v: Wide) -> Wide {
    match v {
        Wide::Number(n) => Wide::Number(n ^ x as u64),
        Wide::Empty => Wide::Empty,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn c_wide(x: u32, v: Wide) -> u64 {
    match v {
        Wide::Number(n) => n,
        Wide::Empty => x as u64,
    }
}

#[repr(u64)]
pub enum LongTag {
    Unsigned(u16) = 0x1_0000_0000,
    Signed(i16),
}

#[unsafe(no_mangle)]
pub fn long_tag(v: LongTag) -> i32 {
    match v {
        LongTag::Unsigned(n) => n as i32,
        LongTag::Signed(n) => n as i32,
    }
}

#[repr(C, u8)]
pub enum Sample {
    Idle,
    Value(f32),
}

#[unsafe(no_mangle)]
pub fn float_sample(v: Sample) -> Sample {
    match v {
        Sample::Idle => Sample::Idle,
        Sample::Value(x) => Sample::Value(-x),
    }
}
