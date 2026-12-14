#![no_std]

#[unsafe(no_mangle)]
pub fn sum_words(a: &[u32; 4]) -> u32 {
    a.iter().sum::<u32>()
}

#[unsafe(no_mangle)]
pub fn product_words(a: &[u32; 3]) -> u32 {
    a.iter().copied().product()
}

#[unsafe(no_mangle)]
pub fn count_windows(a: &[u8]) -> usize {
    a.windows(3).skip(2).count()
}

#[unsafe(no_mangle)]
pub fn reduce_words(a: &[u32; 3], x: u32) -> u32 {
    a.iter().fold(x, |acc, &word| acc.rotate_left(5) ^ word)
}

#[unsafe(no_mangle)]
pub fn reduce_backwards(a: &[u32; 4]) -> u32 {
    a.iter().copied().rfold(7u32, |acc, word| acc.rotate_left(3) ^ word)
}

#[unsafe(no_mangle)]
pub fn byte_sum(s: &str) -> u32 {
    s.bytes().take(3).fold(0u32, |acc, b| acc + b as u32)
}

#[unsafe(no_mangle)]
pub fn any_large(a: &[u32; 3], threshold: u32) -> bool {
    a.iter().any(|&v| v > threshold)
}

#[unsafe(no_mangle)]
pub fn all_nonzero(a: &[u32; 3]) -> bool {
    a.iter().copied().all(|v| v != 0)
}

#[unsafe(no_mangle)]
pub fn count_probes(a: &[u32; 4]) -> u32 {
    let mut probes = 0u32;
    let found = a.iter().any(|&v| {
        probes += 1;
        v == 9
    });
    probes ^ ((found as u32) << 8)
}

#[unsafe(no_mangle)]
pub fn visit_items(a: &mut [u32; 3], mask: u32) {
    a.iter_mut().for_each(|word| { *word ^= mask; });
}

#[unsafe(no_mangle)]
pub fn local_predicate(a: &[u32; 4], mask: u32) -> bool {
    let matches = move |word: u32| (word & mask) == 1;
    a.iter().copied().skip(1).any(matches)
}

#[unsafe(no_mangle)]
pub fn sum_in_expr(a: &[u32; 3]) -> u32 {
    7u32.wrapping_add(a.iter().sum())
}
