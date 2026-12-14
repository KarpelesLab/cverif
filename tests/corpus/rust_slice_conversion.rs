#![no_std]

use core::convert::TryInto;

#[unsafe(no_mangle)]
pub fn packet(a: &[u8; 6]) -> u32 {
    u32::from_be_bytes(a[1..5].try_into().unwrap())
}

#[unsafe(no_mangle)]
pub fn guarded(a: &[u8]) -> u32 {
    if a.len() < 4 {
        return 0;
    }
    u32::from_le_bytes(a[..4].try_into().unwrap())
}

#[unsafe(no_mangle)]
pub fn exactly_four(a: &[u8]) -> u32 {
    if a.len() == 4 {
        u32::from_be_bytes(a.try_into().expect("four"))
    } else {
        9
    }
}

#[unsafe(no_mangle)]
pub fn words(a: &[u16; 4]) -> u16 {
    let pair: [u16; 2] = a[1..3].try_into().unwrap();
    pair[0] ^ pair[1].rotate_left(1)
}

#[unsafe(no_mangle)]
pub fn borrowed(a: &[u16; 4]) -> u16 {
    let pair: &[u16; 2] = (&a[2..]).try_into().unwrap();
    pair[0]
}

#[unsafe(no_mangle)]
pub fn change(a: &mut [u8; 4], x: u8) {
    let pair: &mut [u8; 2] = (&mut a[1..3]).try_into().unwrap();
    pair[1] = x;
}

#[unsafe(no_mangle)]
pub fn fallback(a: &[u8]) -> u32 {
    u32::from_ne_bytes(a.try_into().unwrap_or([0; 4]))
}

#[unsafe(no_mangle)]
pub fn optional(a: &[u8]) -> Option<u32> {
    let data: [u8; 4] = a.try_into().ok()?;
    Some(u32::from_be_bytes(data))
}

#[unsafe(no_mangle)]
pub fn array_tail(a: &[u8; 5]) -> [u8; 4] {
    a[1..].try_into().unwrap()
}

#[unsafe(no_mangle)]
pub fn eager(mut a: [u8; 4]) -> u32 {
    let saved: [u8; 4] = a.as_slice().try_into().unwrap_or({
        a[1] = 8;
        [0; 4]
    });
    u32::from_le_bytes(saved) ^ u32::from_le_bytes(a)
}
