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

#[unsafe(no_mangle)]
pub fn lookup_nth(a: &[u32; 4], n: usize) -> u32 {
    a.iter().nth(n).copied().unwrap_or(13)
}

#[unsafe(no_mangle)]
pub fn lookup_tail(a: &[u32; 5], n: usize) -> u32 {
    a.iter().copied().nth_back(n).unwrap_or(17)
}

#[unsafe(no_mangle)]
pub fn select_next(a: &mut [u32; 4], v: u32) {
    if let Some(dst) = a.iter_mut().skip(1).next() {
        *dst = v ^ 19;
    }
}

#[unsafe(no_mangle)]
pub fn select_back(a: &[u32]) -> u32 {
    a.iter().next_back().copied().unwrap_or(23)
}

#[unsafe(no_mangle)]
pub fn last_byte(a: &str) -> u32 {
    a.bytes().last().unwrap_or(27) as u32
}

#[unsafe(no_mangle)]
pub fn find_first(a: &[u32; 4], x: u32) -> usize {
    a.iter().position(|&v| v == x).unwrap_or(31)
}

#[unsafe(no_mangle)]
pub fn find_last(a: &[u32; 4], x: u32) -> usize {
    a.iter().copied().rposition(|v| v == x).unwrap_or(35)
}

#[unsafe(no_mangle)]
pub fn find_transformed(a: &[u32; 5], x: u32) -> usize {
    a.iter().rev().skip(1).rposition(|&v| v < x).unwrap_or(39)
}

#[unsafe(no_mangle)]
pub fn range_count(n: u32) -> usize {
    (3u32..n).step_by(2).count()
}

#[unsafe(no_mangle)]
pub fn range_fold(x: u32) -> u32 {
    (1u32..5).rev().fold(x, |v, n| v.rotate_left(3) ^ n)
}

#[unsafe(no_mangle)]
pub fn range_sum() -> u32 {
    (2..6).sum::<u32>()
}

#[unsafe(no_mangle)]
pub fn range_last(x: i32) -> i32 {
    (-7i32..x).last().unwrap_or(42)
}

#[unsafe(no_mangle)]
pub fn range_position(x: u32) -> usize {
    (1u32..5).position(|v| v == x).unwrap_or(8)
}
