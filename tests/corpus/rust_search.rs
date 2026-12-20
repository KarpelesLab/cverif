#![no_std]

#[unsafe(no_mangle)]
pub fn includes(a: &[i16; 4], x: i16) -> bool {
    a.contains(&x)
}

#[unsafe(no_mangle)]
pub fn member(a: &[u32; 3]) -> bool {
    a.contains(&17)
}

#[unsafe(no_mangle)]
pub fn search(a: &[i32; 5], x: i32) -> usize {
    match a.binary_search(&x) {
        Ok(i) => i,
        Err(i) => i + 21,
    }
}

#[unsafe(no_mangle)]
pub fn reverse(a: &[u16; 4], key: u16) -> usize {
    match a.binary_search_by(|v| key.cmp(v)) {
        Ok(i) => i + 9,
        Err(i) => i,
    }
}

#[unsafe(no_mangle)]
pub fn low_bits(a: &[u32; 3], key: &u32) -> usize {
    match a.binary_search_by_key(key, |&x| x & 7) {
        Ok(i) => i,
        Err(i) => 14 - i,
    }
}

#[unsafe(no_mangle)]
pub fn split(a: &[u8; 5], x: u8) -> usize {
    a.partition_point(|&v| v < x)
}

#[unsafe(no_mangle)]
pub fn calls(a: &[u32; 4], x: u32) -> u32 {
    let mut log = 0u32;
    let pos = a.partition_point(|&v| {
        log = log.rotate_left(7) ^ v;
        v <= x
    });
    log ^ pos as u32
}

#[unsafe(no_mangle)]
pub fn duplicates(a: &[u32; 3]) -> u32 {
    let mut calls = 0u32;
    let result = a.binary_search_by(|v| {
        calls = calls + 1;
        v.cmp(&11)
    });
    match result {
        Ok(i) => i as u32 + calls * 7,
        Err(i) => i as u32 + calls * 13,
    }
}

#[unsafe(no_mangle)]
pub fn view(a: &[u32; 5], x: u32) -> usize {
    a[1..4].partition_point(|&v| v < x)
}
