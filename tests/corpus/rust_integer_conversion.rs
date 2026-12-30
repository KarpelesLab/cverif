#![no_std]

#[unsafe(no_mangle)]
pub fn payload_len(payload: &[u8]) -> u16 {
    if payload.len() > u16::MAX as usize {
        return 19;
    }
    u16::try_from(payload.len()).expect("payload too large")
}

#[unsafe(no_mangle)]
pub fn queue_len(len: usize) -> u32 {
    u32::try_from(len).unwrap().wrapping_add(9)
}

#[unsafe(no_mangle)]
pub fn short(x: u32) -> u16 {
    let len = x & 0x7fff;
    len.try_into().unwrap()
}

#[unsafe(no_mangle)]
pub fn signed(x: i32) -> i16 {
    let limited = (x << 17) >> 17;
    <i16 as TryFrom<i32>>::try_from(limited).unwrap()
}

#[unsafe(no_mangle)]
pub fn positive(x: i32) -> u16 {
    let limited = x & 0x3fff;
    <i32 as core::convert::TryInto<u16>>::try_into(limited).expect("small")
}

#[unsafe(no_mangle)]
pub fn smaller(x: u32) -> i16 {
    TryInto::<i16>::try_into(x & 0x1fff).unwrap()
}

#[unsafe(no_mangle)]
pub fn via_wide(x: u32) -> u32 {
    let y = i128::try_from(x).unwrap();
    u32::try_from(y).unwrap().wrapping_add(5)
}
