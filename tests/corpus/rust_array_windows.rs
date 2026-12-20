#![no_std]

const WIDTH: usize = 3;

#[unsafe(no_mangle)]
pub fn count_windows(a: &[u16]) -> usize {
    a.array_windows::<WIDTH>().count()
}

#[unsafe(no_mangle)]
pub fn lookup(a: &[u32], i: usize) -> u32 {
    if let Some(window) = a.array_windows::<3>().nth(i) {
        window[2]
    } else {
        19
    }
}

#[unsafe(no_mangle)]
pub fn back(a: &[u16]) -> Option<&[u16; 2]> {
    a.array_windows::<2>().nth_back(1)
}

#[unsafe(no_mangle)]
pub fn decode(a: &[u8; 5]) -> u16 {
    let mut result = 17u16;
    for bytes in a.array_windows::<{ 1 + 1 }>() {
        result = result.rotate_left(3) ^ u16::from_be_bytes(*bytes);
    }
    result
}

#[unsafe(no_mangle)]
pub fn reverse(a: &[u32; 5]) -> u32 {
    let mut out = 0u32;
    for (i, w) in a.array_windows::<3>().enumerate().rev() {
        out = out.rotate_left(1) ^ w[1] ^ i as u32;
    }
    out
}

#[unsafe(no_mangle)]
pub fn adjacent(a: [u8; 4]) -> bool {
    a.array_windows::<2>().any(|w| w[0] > w[1])
}

#[unsafe(no_mangle)]
pub fn zipped(a: &[u16; 6], b: &[u16; 4]) -> u16 {
    let mut n = 0u16;
    for (x, y) in a.array_windows::<2>().step_by(2).zip(b.array_windows::<3>()) {
        n = n.wrapping_add(x[0] ^ y[2]);
    }
    n
}

#[unsafe(no_mangle)]
pub fn once(a: &[u8]) -> usize {
    let mut n = 2usize;
    let count = {
        n = n.wrapping_add(1);
        a
    }
    .array_windows::<1>()
    .skip(n)
    .count();
    count ^ n
}

#[unsafe(no_mangle)]
pub fn borrow_pair(a: &[u32; 5]) -> u32 {
    let mut acc = 0u32;
    for [x, y] in a.array_windows::<2>() {
        acc = acc.wrapping_add(*x ^ (*y).rotate_left(7));
    }
    acc
}

#[unsafe(no_mangle)]
pub fn copy_triple(a: &[u16; 5]) -> u16 {
    let mut acc = 0u16;
    for &[x, _, z] in a.array_windows::<3>().rev() {
        acc = acc.rotate_left(5) ^ x.wrapping_sub(z);
    }
    acc
}
