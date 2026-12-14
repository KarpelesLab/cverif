#![no_std]

use core::convert::TryFrom;

type Header = [u8; 4];

#[unsafe(no_mangle)]
pub fn explicit_array(a: &[u8; 6]) -> u32 {
    let bytes = <[u8; 4]>::try_from(&a[1..5]).unwrap();
    u32::from_be_bytes(bytes)
}

#[unsafe(no_mangle)]
pub fn explicit_alias(a: &[u8]) -> u32 {
    u32::from_le_bytes(Header::try_from(a).unwrap_or([5; 4]))
}

#[unsafe(no_mangle)]
pub fn explicit_borrow(a: &[u32]) -> u32 {
    if a.len() == 3 {
        <&[u32; 3]>::try_from(a).expect("three")[1]
    } else {
        12
    }
}

#[unsafe(no_mangle)]
pub fn explicit_write(a: &mut [u16; 6], value: u16) {
    let pair = <&mut [u16; 2]>::try_from(&mut a[2..4]).unwrap();
    pair[1] = value;
}

#[unsafe(no_mangle)]
pub fn explicit_temp(a: &[u32; 4]) -> u32 {
    <[u32; 2]>::try_from(&a[2..]).unwrap()[0]
}

#[unsafe(no_mangle)]
pub fn explicit_option(a: &[u8]) -> Option<u32> {
    let bytes = <[u8; 4] as TryFrom<&[u8]>>::try_from(a).ok()?;
    Some(u32::from_ne_bytes(bytes))
}

#[unsafe(no_mangle)]
pub fn explicit_into(a: &[u32; 3]) -> u32 {
    <&[u32] as core::convert::TryInto<[u32; 3]>>::try_into(a).unwrap()[2]
}

#[unsafe(no_mangle)]
pub fn convertible(a: &[u8]) -> bool {
    <[u8; 5]>::try_from(a).is_ok()
}

#[unsafe(no_mangle)]
pub fn wrong_length(a: &[u16]) -> bool {
    <&[u16; 2]>::try_from(a).is_err()
}
