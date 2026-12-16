#![no_std]

#[unsafe(no_mangle)]
pub fn mapped_left(a: &[u32; 3], b: &[u32; 2]) -> u32 {
    a.iter()
        .map(|&x| x + 1)
        .zip(b.iter().copied())
        .map(|(x, y)| x ^ y)
        .sum()
}

#[unsafe(no_mangle)]
pub fn mapped_right(a: &[u32; 2], b: &[u32; 3]) -> u32 {
    let mut n = 0u32;
    let mut out = 0u32;
    for (&x, y) in a.iter().zip(b.iter().map(|&y| {
        n += 1;
        y ^ n
    })) {
        out = out.rotate_left(3) ^ x ^ y;
    }
    out + n * 19
}

#[unsafe(no_mangle)]
pub fn mapped_both(a: &[u32; 2], b: &[u32; 3]) -> u32 {
    let mut state = 23u32;
    a.iter()
        .map(|&x| {
            state = state.rotate_left(7) ^ x;
            state
        })
        .zip(b.iter().map(|&y| y * 9))
        .fold(3u32, |acc, (x, y)| acc.rotate_left(2) ^ x ^ y)
}

#[unsafe(no_mangle)]
pub fn mapped_back(a: &[u32; 3], b: &[u32; 2]) -> u32 {
    a.iter()
        .rev()
        .map(|&x| x ^ 53)
        .zip(b.iter().copied().map(|y| y + 37))
        .rfold(7u32, |acc, (x, y)| acc.rotate_left(11) ^ x ^ y)
}

#[unsafe(no_mangle)]
pub fn mapped_take(a: &mut [u32; 3], b: [u32; 3]) {
    for (x, y) in a.iter_mut().zip(b.iter().map(|&v| v + 29)).take(2) {
        *x ^= y;
    }
}

#[unsafe(no_mangle)]
pub fn mapped_find(a: &[u32; 3], b: &[u32; 3]) -> u32 {
    let mut last = 0u32;
    let _ = a.iter()
        .map(|&x| x ^ 47)
        .zip(b.iter().map(|&y| {
            last = y;
            y
        }))
        .find(|&(x, y)| x == y);
    last
}

#[unsafe(no_mangle)]
pub fn mapped_nth(a: &[u32; 3], b: &[u32; 3]) -> u32 {
    let mut acc = 31u32;
    let Some((x, &y)) = a.iter()
        .map(|&v| {
            acc = acc.rotate_left(5) ^ v;
            acc
        })
        .zip(b)
        .nth(1) else { return 0; };
    x ^ y
}

#[unsafe(no_mangle)]
pub fn mapped_order(a: &[u32; 2], b: &[u32; 2]) -> u32 {
    let mut log = 0u32;
    let trace = &raw mut log;
    let _ = a.iter()
        .map(|&x| {
            unsafe { *trace = (*trace).rotate_left(13) ^ x; }
            x
        })
        .zip(b.iter().map(|&y| {
            unsafe { *trace = (*trace).rotate_left(17) ^ y; }
            y
        }))
        .count();
    log
}
