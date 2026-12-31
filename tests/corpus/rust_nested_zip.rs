#![no_std]

#[inline(always)]
fn indices(len: usize) -> impl Iterator<Item = (usize, usize)> {
    (0..len).step_by(2).zip((0..len).skip(1).step_by(2))
}

#[unsafe(no_mangle)]
pub fn expand(input: &[u8; 3], output: &mut [u8; 6]) {
    for (byte, (i, j)) in input.iter().zip(indices(6)) {
        output[i] = *byte >> 4;
        output[j] = *byte & 15;
    }
}

#[unsafe(no_mangle)]
pub fn blend(input: &[u8; 4]) -> u32 {
    let mut n = 0u32;
    for (&byte, (a, b)) in input.iter().zip((1usize..5).zip((3usize..6).rev())) {
        n = n.wrapping_add((byte as u32) * ((a + b * 3) as u32));
    }
    n
}
