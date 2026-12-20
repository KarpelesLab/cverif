#![no_std]

const WIDTH: usize = 4;

#[unsafe(no_mangle)]
pub fn lengths(a: &[u16]) -> usize {
    let (groups, tail) = a.as_chunks::<WIDTH>();
    groups.len() ^ tail.len().rotate_left(13)
}

#[unsafe(no_mangle)]
pub fn forward(a: &[u32]) -> u32 {
    let (groups, tail) = a.as_chunks::<2>();
    if let Some(g) = groups.last() {
        g[1] ^ tail.first().copied().unwrap_or(17)
    } else {
        23
    }
}

#[unsafe(no_mangle)]
pub fn backward(a: &[u16]) -> u16 {
    let (head, groups) = a.as_rchunks::<4>();
    if groups.len() >= 2 {
        groups[1][2] ^ head.first().copied().unwrap_or(19)
    } else {
        23
    }
}

#[unsafe(no_mangle)]
pub fn fill_front(a: &mut [u16; 8]) {
    let (groups, tail) = a.as_chunks_mut::<{ 1 + 2 }>();
    groups[1][1] = tail[0] ^ 29;
    tail[1] = groups[0][2];
}

#[unsafe(no_mangle)]
pub fn fill_end(a: &mut [u32]) {
    let (head, groups) = a.as_rchunks_mut::<2>();
    if !head.is_empty() && !groups.is_empty() {
        head[0] = groups[0][1].wrapping_add(31);
        groups[0][0] = head[0] ^ 37;
    }
}

#[unsafe(no_mangle)]
pub fn words(a: &[u8]) -> &[[u8; 4]] {
    a.as_rchunks::<4>().1
}

#[unsafe(no_mangle)]
pub fn tail(a: &[u32]) -> &[u32] {
    a.as_chunks::<4>().1
}

#[unsafe(no_mangle)]
pub fn flatten(a: &[[u16; 3]]) -> &[u16] {
    a.as_flattened()
}

#[unsafe(no_mangle)]
pub fn flatten_mut(a: &mut [u32; 5]) {
    let (pairs, _) = a.as_chunks_mut::<2>();
    pairs.as_flattened_mut()[3] = 41;
}

#[unsafe(no_mangle)]
pub fn once(a: &[u8]) -> usize {
    let mut calls = 0usize;
    let (parts, rest) = {
        calls = calls.wrapping_add(1);
        a
    }
    .as_chunks::<2>();
    parts.len() ^ rest.len() ^ calls
}

#[unsafe(no_mangle)]
pub fn decode(a: &[u8; 5]) -> u16 {
    let (groups, rest) = a.as_chunks::<2>();
    let mut result = rest[0] as u16;
    for bytes in groups {
        result ^= u16::from_be_bytes(*bytes);
    }
    result
}

#[unsafe(no_mangle)]
pub fn update_pairs(a: &mut [u8; 7]) {
    let (_, groups) = a.as_rchunks_mut::<2>();
    for pair in groups {
        pair[0] = pair[1].wrapping_add(43);
    }
}
