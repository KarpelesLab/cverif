#![no_std]

#[unsafe(no_mangle)]
pub fn byte(x: Result<bool, u8>) -> u32 {
    match x {
        Ok(true) => 10,
        Ok(false) => 20,
        Err(e) => u32::from(e),
    }
}

#[unsafe(no_mangle)]
pub fn both(x: Result<bool, bool>) -> u8 {
    match x {
        Ok(v) => u8::from(v),
        Err(v) => u8::from(v) + 3,
    }
}

#[unsafe(no_mangle)]
pub fn either(x: u8, y: bool, ok: bool) -> Result<u8, bool> {
    if ok { Ok(x ^ 4) } else { Err(y) }
}

#[unsafe(no_mangle)]
pub fn mask(x: Result<u16, bool>) -> u16 {
    match x {
        Ok(v) => v ^ 25,
        Err(true) => 77,
        Err(false) => 33,
    }
}

#[unsafe(no_mangle)]
pub fn extend(x: Result<bool, i8>) -> Result<bool, i32> {
    Ok(!x?)
}

#[unsafe(no_mangle)]
pub fn count(x: Result<u64, bool>) -> u64 {
    x.unwrap_or_else(|v| u64::from(v) ^ 9)
}

#[unsafe(no_mangle)]
pub fn point(x: Result<char, u32>) -> u32 {
    match x {
        Ok(c) => u32::from(c) ^ 37,
        Err(i) => i,
    }
}

#[unsafe(no_mangle)]
pub fn tag(x: char, v: i32) -> Result<i32, char> {
    if v < 0 { Err(x) } else { Ok(v) }
}

#[unsafe(no_mangle)]
pub fn valid(x: Result<u16, char>) -> u32 {
    match x {
        Ok(v) => u32::from(v),
        Err(c) => u32::from(c) ^ 81,
    }
}

#[unsafe(no_mangle)]
pub fn select(x: Result<char, bool>) -> Result<bool, char> {
    match x {
        Ok(c) => Err(c),
        Err(v) => Ok(!v),
    }
}
