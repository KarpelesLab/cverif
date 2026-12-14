#![no_std]

#[unsafe(no_mangle)]
pub fn reverse_indices(a: &[u32; 4]) -> u32 {
    let mut x = 7u32;
    for i in (0..4).rev() {
        x = x.rotate_left(5) ^ a[i];
    }
    x
}

#[unsafe(no_mangle)]
pub fn reverse_signed(x: u32) -> u32 {
    let mut v = x;
    for i in (-3i8..=2).rev().step_by(2) {
        v = v.rotate_left(5) ^ (i as u32);
    }
    v
}

#[unsafe(no_mangle)]
pub fn reverse_chars(x: u32) -> u32 {
    let mut v = x;
    for c in ('\u{d7fe}'..='\u{e001}').rev() {
        v = v.rotate_left(5) ^ (c as u32);
    }
    v
}

#[unsafe(no_mangle)]
pub fn range_take(a: &[u32]) -> u32 {
    let mut x = 3u32;
    for i in (0..a.len()).rev().take(2) {
        x = x.rotate_left(5) ^ a[i];
    }
    x
}

#[unsafe(no_mangle)]
pub fn enumerate_signed(x: u32) -> u32 {
    let mut v = x;
    for (i, n) in (-2i16..3).enumerate().rev().take(3) {
        v = v.rotate_left(5) ^ (n as u32) ^ ((i as u32) << 7);
    }
    v
}

#[unsafe(no_mangle)]
pub fn zip_range(a: &[u32; 5]) -> u32 {
    let mut x = 5u32;
    for (&word, n) in a.iter().zip(3u32..6) {
        x = x.rotate_left(5) ^ word ^ n;
    }
    x
}

#[unsafe(no_mangle)]
pub fn zip_indices(a: &[u32; 5]) -> u32 {
    let mut x = 2u32;
    for (n, &word) in (5u32..10).rev().zip(a) {
        x = x.rotate_left(5) ^ word ^ n;
    }
    x
}

#[unsafe(no_mangle)]
pub fn reverse_wide(x: u32) -> u32 {
    let mut v = x;
    for n in (0xffff_ffff_ffff_fffcu64..=u64::MAX).rev() {
        v = v.rotate_left(5) ^ (n as u32);
    }
    v
}

#[unsafe(no_mangle)]
pub fn short_dynamic(low: i32, high: i32) -> u32 {
    let mut x = 6u32;
    for i in (low..high).rev().take(3) {
        x = x.rotate_left(5) ^ (i as u32);
    }
    x
}
