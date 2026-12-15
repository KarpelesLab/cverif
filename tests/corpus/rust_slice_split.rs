#![no_std]

#[unsafe(no_mangle)]
pub fn first(a: &[u32]) -> u32 {
    match a.split_first() {
        None => 19,
        Some((&word, tail)) => word ^ tail.len() as u32,
    }
}

#[unsafe(no_mangle)]
pub fn last(a: &[u16]) -> u32 {
    if let Some((word, rest)) = a.split_last() {
        *word as u32 ^ rest.first().copied().unwrap_or(23) as u32
    } else {
        29
    }
}

#[unsafe(no_mangle)]
pub fn update(a: &mut [u32]) {
    if let Some((left, tail)) = a.split_first_mut() {
        if let Some((right, _)) = tail.split_last_mut() {
            *right = *left ^ 31;
        }
    }
}

#[unsafe(no_mangle)]
pub fn checked(a: &[u32], i: usize) -> u32 {
    match a.split_at_checked(i) {
        Some((_, rest)) => rest.first().copied().unwrap_or(37),
        None => 41,
    }
}

#[unsafe(no_mangle)]
pub fn checked_update(a: &mut [u16], i: usize) {
    if let Some((left, right)) = a.split_at_mut_checked(i) {
        if let Some(v) = right.first_mut() {
            *v = left.len() as u16 ^ 43;
        }
    }
}

#[unsafe(no_mangle)]
pub fn checked_string(i: usize) -> usize {
    match "aé!".split_at_checked(i) {
        Some((_, right)) => right.len(),
        None => 47,
    }
}

#[unsafe(no_mangle)]
pub fn prefix(a: &[u32]) -> u32 {
    if let Some(head) = a.first_chunk::<3>() {
        head[2]
    } else {
        53
    }
}

#[unsafe(no_mangle)]
pub fn suffix(a: &mut [u16]) {
    if let Some(tail) = a.last_chunk_mut::<2>() {
        tail[0] = 59;
    }
}

#[unsafe(no_mangle)]
pub fn chunks(a: &mut [u32]) {
    if let Some((head, tail)) = a.split_first_chunk_mut::<2>() {
        if let Some((_, end)) = tail.split_last_chunk_mut::<3>() {
            end[1] = head[0] ^ 61;
        }
    }
}

#[unsafe(no_mangle)]
pub fn empty(a: &[u32]) -> usize {
    let (rest, empty) = a.split_last_chunk::<0>().unwrap();
    rest.len() ^ empty.len() ^ 67
}

#[unsafe(no_mangle)]
pub fn once(a: &[u32]) -> usize {
    let mut count = 0usize;
    let parts = {
        count = count.wrapping_add(1);
        a
    }.split_at_checked({
        count = count.wrapping_mul(3);
        count
    });
    if let Some((l, r)) = parts {
        l.len() ^ r.len() ^ count
    } else {
        count ^ 71
    }
}
