#![no_std]

#[unsafe(no_mangle)]
pub fn ascending(a: &[i32; 4]) -> bool {
    a.is_sorted()
}

#[unsafe(no_mangle)]
pub fn strict(a: &[u32; 3]) -> bool {
    a.is_sorted_by(|x, y| x < y)
}

#[unsafe(no_mangle)]
pub fn reverse_keys(a: &[u32; 3]) -> bool {
    a.iter().rev().copied().is_sorted_by_key(|x| x & 7)
}

#[unsafe(no_mangle)]
pub fn until_inversion(a: &[u32; 3]) -> u32 {
    let mut log = 0u32;
    let ok = a.iter().is_sorted_by(|&&x, &&y| {
        log = log.rotate_left(3) ^ x;
        x >= y
    });
    log + ok as u32
}

#[unsafe(no_mangle)]
pub fn filtered(a: &[u32; 3]) -> bool {
    a.iter().filter(|&&x| x != 17).is_sorted()
}

#[unsafe(no_mangle)]
pub fn count_keys(a: &[u32; 4]) -> u32 {
    let mut calls = 0u32;
    let ok = a.is_sorted_by_key(|&v| {
        calls += 1;
        v ^ 19
    });
    calls + ok as u32
}
