#![no_std]

#[unsafe(no_mangle)]
pub fn nested_limited(a: &[u32; 5], b: &[u32; 5], c: &[u32; 4]) -> u32 {
    let mut left = 0u32;
    let mut right = 0u32;
    let v = a
        .iter()
        .map(|&x| {
            left += x;
            left
        })
        .take(2)
        .zip(
            b.iter()
                .rev()
                .map(|&y| y ^ 7)
                .skip(1)
                .take(3)
                .zip(
                    c.iter()
                        .inspect(|&&z| {
                            right += z;
                        })
                        .take(3),
                )
                .take(2),
        )
        .map(|(x, (y, &z))| x ^ y ^ z)
        .sum::<u32>();
    v ^ left ^ right
}

#[unsafe(no_mangle)]
pub fn nested_back(a: &[u32; 2], b: &[u32; 5], c: &[u32; 4]) -> u32 {
    a.iter()
        .zip(
            b.iter()
                .map(|&y| y * 11)
                .take(4)
                .skip(1)
                .zip(c.iter().map(|&z| z + 17).take(3))
                .skip(1),
        )
        .rfold(1u32, |acc, (&x, (y, z))| acc.rotate_left(2) ^ x ^ y ^ z)
}

#[unsafe(no_mangle)]
pub fn nested_enum(a: &[u32; 3], b: &[u32; 6]) -> u32 {
    let mut v = 0u32;
    for (&x, (i, y)) in a.iter().zip(b.iter().map(|&y| y + 9).enumerate().skip(2).take(3)) {
        v += (x ^ y) * i as u32;
    }
    v
}

#[unsafe(no_mangle)]
pub fn nested_dynamic(a: &[u32; 3], b: &[u32; 4], n: usize) -> u32 {
    let mut total = 0u32;
    let _ = a
        .iter()
        .inspect(|&&x| {
            total += x;
        })
        .take(n)
        .zip(b.iter().map(|&y| y + 3).enumerate().take(n))
        .count();
    total
}
