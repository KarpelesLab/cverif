#![no_std]

#[unsafe(no_mangle)]
pub fn zip_sum(a: &[u8; 3], b: &[u8; 4], c: &[u8; 2]) -> u32 {
    a.iter()
        .zip(b.iter().zip(c))
        .map(|(&x, (&y, &z))| x as u32 + 5 * y as u32 + 11 * z as u32)
        .sum::<u32>()
}

#[unsafe(no_mangle)]
pub fn zip_back(a: &[u8; 2], b: &[u8; 4]) -> u32 {
    a.iter()
        .rev()
        .zip(b.iter().skip(1).enumerate().rev())
        .rfold(7u32, |n, (&x, (i, &y))| n * 19 + (x ^ y) as u32 + i as u32)
}

#[unsafe(no_mangle)]
pub fn zip_filter(a: &[u8; 3], b: &[u8; 2], c: &[u8; 4]) -> usize {
    a.iter()
        .zip(b.iter().zip(c.iter().rev()))
        .filter(|&(&x, (&y, &z))| x ^ y == z)
        .count()
}

#[inline(always)]
fn offsets(n: usize) -> impl Iterator<Item = (usize, usize)> {
    (0..n).zip((1..n).rev())
}

#[unsafe(no_mangle)]
pub fn zip_indices(a: &[u8; 3]) -> usize {
    a.iter()
        .zip(offsets(4))
        .map(|(&x, (i, j))| x as usize * i + j)
        .sum::<usize>()
}
