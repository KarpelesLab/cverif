#![no_std]

#[unsafe(no_mangle)]
pub fn reduce_word(a: &[u32; 3]) -> u32 {
    a.iter().copied().reduce(|x, y| x.rotate_left(5) ^ y).unwrap_or(11)
}

#[unsafe(no_mangle)]
pub fn reduce_filtered(a: &[u32; 3]) -> u32 {
    a.iter().filter(|&&v| v < 13).copied().reduce(|x, y| x + y).unwrap_or(17)
}

#[unsafe(no_mangle)]
pub fn reduce_ref(a: &[u32; 3]) -> u32 {
    a.iter().reduce(|x, y| if *x < *y { x } else { y }).copied().unwrap_or(19)
}

#[unsafe(no_mangle)]
pub fn smallest_key(a: &[u32; 3]) -> u32 {
    a.iter().min_by_key(|&&x| x & 7).copied().unwrap_or(23)
}

#[unsafe(no_mangle)]
pub fn greatest_key(a: &[i32; 3]) -> i32 {
    a.iter().copied().max_by_key(|&x| x >> 3).unwrap_or(29)
}

#[unsafe(no_mangle)]
pub fn key_order(a: &[u32; 3]) -> u32 {
    let mut calls = 0u32;
    let result = a.iter().rev().copied().min_by_key(|&x| {
        calls += 1;
        x ^ calls
    });
    result.unwrap_or(31) + calls
}

#[unsafe(no_mangle)]
pub fn bool_key(a: &[u32; 3]) -> u32 {
    a.iter().copied().max_by_key(|&v| v == 37).unwrap_or(41)
}

#[unsafe(no_mangle)]
pub fn reduced_range(x: u32) -> u32 {
    (1u32..4).map(|i| x.rotate_left(i)).reduce(|v, w| v ^ w).unwrap_or(43)
}

#[unsafe(no_mangle)]
pub fn compare_masked(a: &[u32; 3]) -> u32 {
    a.iter().min_by(|&&x, &&y| (x & 15).cmp(&(y & 15))).copied().unwrap_or(47)
}

#[unsafe(no_mangle)]
pub fn compare_signed(a: &[i32; 3]) -> i32 {
    a.iter().rev().copied().max_by(|x, y| y.cmp(x)).unwrap_or(53)
}

#[unsafe(no_mangle)]
pub fn compare_filtered(a: &[u32; 3]) -> u32 {
    let mut log = 0u32;
    let selected = a.iter().copied().filter(|&x| x != 59).max_by(|&x, &y| {
        log = log.rotate_left(7) ^ x;
        x.cmp(&y)
    });
    selected.unwrap_or(61) ^ log
}
