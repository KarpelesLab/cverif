#![no_std]

#[unsafe(no_mangle)]
pub fn pair(src: &[u8], dst: &mut [u16]) {
    if src.len() >= 4 && dst.len() >= 2 {
        dst[0] = u16::from_be_bytes([src[0], src[1]]);
        dst[1] = u16::from_be_bytes([src[2], src[3]]);
    }
}

#[unsafe(no_mangle)]
pub fn split(dst: &mut [u8], src: &[u16]) {
    if src.len() == 2 && dst.len() == 4 {
        dst[0] = src[0] as u8;
        dst[1] = (src[0] >> 8) as u8;
        dst[2] = src[1] as u8;
        dst[3] = (src[1] >> 8) as u8;
    }
}

#[unsafe(no_mangle)]
pub fn replace(a: &mut [u8], b: &mut [u8]) -> u8 {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    let old = a[0];
    b[0] = 7;
    a[0] ^ old
}

#[unsafe(no_mangle)]
pub fn first(text: &str, dst: &mut [u8]) -> u8 {
    if text.is_empty() || dst.is_empty() {
        return 0;
    }
    let old = text.as_bytes()[0];
    dst[0] = 21;
    text.as_bytes()[0] ^ old
}
