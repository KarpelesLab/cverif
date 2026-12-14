#![no_std]

#[unsafe(no_mangle)]
pub fn zipped_sum(a: &[u32; 3], b: &[u32; 2]) -> u32 {
    a.iter().zip(b).map(|(&x, &y)| x.rotate_left(7) ^ y).sum()
}

#[unsafe(no_mangle)]
pub fn zipped_back(a: &[u32; 3], b: &[u32; 3]) -> u32 {
    a.iter().zip(b).rfold(11u32, |acc, (&x, &y)| acc.rotate_left(3) ^ x ^ y)
}

#[unsafe(no_mangle)]
pub fn indexed_map(a: &[u32; 3]) -> u32 {
    a.iter().enumerate().rev().map(|(i, &v)| v.rotate_left(i as u32)).sum()
}

#[unsafe(no_mangle)]
pub fn indexed_any(a: &[u32; 3]) -> bool {
    a.iter().enumerate().any(|(i, &v)| v == (i as u32) + 13)
}

#[unsafe(no_mangle)]
pub fn indexed_filter(a: &[u32; 3]) -> u32 {
    a.iter().enumerate()
        .filter(|&(i, &x)| x > (i as u32) + 16)
        .fold(0u32, |n, (i, &x)| n + x + i as u32)
}

#[unsafe(no_mangle)]
pub fn selected_indices(a: &[u32; 3]) -> u32 {
    a.iter().filter(|&&v| v != 17)
        .enumerate().map(|(i, &x)| x + i as u32).sum()
}

#[unsafe(no_mangle)]
pub fn indexed_loop(a: &[u32; 3]) -> u32 {
    let mut x = 0u32;
    for (i, &word) in a.iter().enumerate().filter(|&(i, &v)| i != 1 && v < 19) {
        x ^= word + i as u32;
    }
    x
}

#[unsafe(no_mangle)]
pub fn mapped_loop(a: &[u32; 3], b: &[u32; 3]) -> u32 {
    let mut x = 0u32;
    for word in a.iter().zip(b).map(|(&x, &y)| x ^ y.rotate_left(5)) {
        x = x.rotate_left(3) ^ word;
    }
    x
}

#[unsafe(no_mangle)]
pub fn pair_fields(a: &[u32; 3]) -> u32 {
    let mut x = 23u32;
    for pair in a.iter().enumerate() {
        x ^= (pair.0 as u32) + *pair.1;
    }
    x
}

#[unsafe(no_mangle)]
pub fn mutate_indexed(a: &mut [u32; 3]) {
    a.iter_mut().enumerate().for_each(|(i, x)| { *x ^= i as u32 + 29; });
}
