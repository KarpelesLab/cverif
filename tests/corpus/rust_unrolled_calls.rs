#![no_std]

#[inline(always)]
fn encode(src: &[u32], dst: &mut [u8]) {
    if src.len() * 4 != dst.len() {
        return;
    }
    for (n, chunk) in src.iter().zip(dst.chunks_exact_mut(4)) {
        chunk.copy_from_slice(&n.to_be_bytes());
    }
}

#[unsafe(no_mangle)]
pub fn encode_signed(src: &[i32], dst: &mut [u8]) {
    let words = unsafe { core::slice::from_raw_parts(src.as_ptr() as *const u32, src.len()) };
    encode(words, dst);
}

#[inline(always)]
fn sum(src: &[u32]) -> u32 {
    let mut total = 0u32;
    for n in src {
        total = total.wrapping_add(*n);
    }
    total
}

#[inline(always)]
fn increment(src: &[u32]) -> u32 {
    sum(src).wrapping_add(7)
}

#[unsafe(no_mangle)]
pub fn adjust(src: &[u32], x: u32) -> u32 {
    let bias = x.rotate_left(3);
    let t = increment(src);
    t ^ bias
}
