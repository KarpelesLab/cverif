#![no_std]

#[unsafe(no_mangle)]
pub fn nested_order(a: &[u32; 2], b: &[u32; 2], c: &[u32; 2]) -> u32 {
    let mut log = 0u32;
    let trace = &raw mut log;
    let _ = a
        .iter()
        .map(|&x| {
            unsafe {
                *trace = (*trace).rotate_left(3) ^ x;
            }
            x
        })
        .zip(
            b.iter()
                .inspect(|&&y| unsafe {
                    *trace = (*trace).rotate_left(7) ^ y;
                })
                .zip(c.iter().map(|&z| {
                    unsafe {
                        *trace = (*trace).rotate_left(11) ^ z;
                    }
                    z
                })),
        )
        .count();
    log
}

#[unsafe(no_mangle)]
pub fn nested_back(a: &[u32; 2], b: &[u32; 4], c: &[u32; 3]) -> u32 {
    a.iter()
        .rev()
        .zip(b.iter().map(|&y| y * 17).zip(c.iter().map(|&z| z + 13)))
        .rfold(1u32, |acc, (&x, (y, z))| acc.rotate_left(2) ^ x ^ y ^ z)
}

#[unsafe(no_mangle)]
pub fn nested_loop(a: &[u32; 2], b: &[u32; 3], c: &[u32; 3]) -> u32 {
    let mut state = 9u32;
    let mut total = 0u32;
    for (&x, (y, &z)) in a.iter().zip(
        b.iter()
            .map(|&y| {
                state = state.rotate_left(5) ^ y;
                state
            })
            .zip(c),
    ) {
        total += x ^ y ^ z;
    }
    state + total
}

#[unsafe(no_mangle)]
pub fn nested_enumerate(a: &[u32; 3], b: &[u32; 3]) -> u32 {
    a.iter()
        .map(|&x| x + 23)
        .zip(b.iter().map(|&y| y * 31).enumerate().rev())
        .map(|(x, (i, y))| x ^ y ^ (i as u32))
        .sum::<u32>()
}

#[unsafe(no_mangle)]
pub fn nested_flat(a: &[u32; 2], b: &[u32; 3], c: &[u32; 2]) -> u32 {
    let mut out = 0u32;
    for (&x, yz) in a.iter().zip(b.iter().zip(c).map(|(&y, &z)| y ^ (z * 41))) {
        out += x + yz;
    }
    out
}

#[unsafe(no_mangle)]
pub fn nested_take(a: &[u32; 3], b: &[u32; 3], c: &[u32; 3]) -> u32 {
    let mut counter = 0u32;
    let n = a
        .iter()
        .map(|&x| x * 29)
        .zip(
            b.iter()
                .inspect(|&&y| {
                    counter += y;
                })
                .zip(c),
        )
        .skip(1)
        .take(1)
        .map(|(x, (&y, &z))| x + y + z)
        .sum::<u32>();
    counter ^ n
}
