#![no_std]

macro_rules! decode_slice {
    ($ty:ty, $src:expr, $dst:expr) => {{
        let src: &[u8] = $src;
        let dst: &mut [$ty] = $dst;
        for (src, dst) in src.chunks_exact(4).zip(dst.iter_mut()) {
            *dst = <$ty>::from_le_bytes(src.try_into().unwrap());
        }
    }};
}

#[unsafe(no_mangle)]
pub fn decode(src: &[u8], dst: &mut [u32]) {
    decode_slice!(u32, src, dst);
}

#[unsafe(no_mangle)]
pub fn encode(src: &[u16], dst: &mut [u8]) {
    for (val, bytes) in src.iter().zip(dst.chunks_exact_mut(2)) {
        bytes.copy_from_slice(&val.to_ne_bytes());
    }
}

#[unsafe(no_mangle)]
pub fn words(src: &[u32], dst: &mut [u32]) {
    for (a, b) in src.iter().zip(dst.iter_mut()) {
        *b = *a;
    }
}

#[unsafe(no_mangle)]
pub fn signed_bytes(dst: &mut [u8], src: &[i8]) {
    for (d, s) in dst.iter_mut().zip(src.iter()) {
        *d = *s as u8;
    }
}

#[unsafe(no_mangle)]
pub fn signed_words(src: &[u16], dst: &mut [i16]) {
    for (s, d) in src.iter().zip(dst.iter_mut()) {
        *d = *s as i16;
    }
}
