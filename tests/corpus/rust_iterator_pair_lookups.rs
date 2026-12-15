#![no_std]

#[unsafe(no_mangle)]
pub fn indexed(a: &[u32], n: usize) -> u32 {
    let found: Option<(usize, &u32)> = a.iter().enumerate().nth(n);
    match found {
        Some((i, &word)) => word ^ (i as u32 + 11),
        None => 17,
    }
}

#[unsafe(no_mangle)]
pub fn last_common(a: &[u32; 4], b: &[u32; 2]) -> u32 {
    let Some((&x, &y)) = a.iter().zip(b).next_back() else {
        return 0;
    };
    x.rotate_left(3) ^ y
}

#[unsafe(no_mangle)]
pub fn reverse_then_index(a: &[u32; 4], n: usize) -> u32 {
    match a.iter().rev().enumerate().nth_back(n) {
        Some((i, v)) => *v ^ (i as u32 + 23),
        None => 0,
    }
}

#[unsafe(no_mangle)]
pub fn change_indexed(a: &mut [u32; 4]) {
    if let Some((i, v)) = a.iter_mut().enumerate().skip(1).rev().next() {
        *v ^= i as u32 + 29;
    }
}

#[unsafe(no_mangle)]
pub fn zipped_range(a: &[u32; 4]) -> u32 {
    match a.iter().zip(7u32..10).last() {
        Some((&word, n)) => word ^ n,
        None => 0,
    }
}

#[unsafe(no_mangle)]
pub fn find_indexed(a: &[u32; 3], key: u32) -> u32 {
    let mut calls = 0u32;
    let found = a.iter().enumerate().find(|&(i, &word)| {
        calls = calls * 5 + i as u32 + 1;
        word == key
    });
    match found {
        Some((i, &word)) => word ^ (i as u32) ^ calls,
        None => calls,
    }
}

#[unsafe(no_mangle)]
pub fn reverse_find(a: &[u32; 3], b: &[u32; 2]) -> u32 {
    match a.iter().zip(b).rfind(|&(&x, &y)| x > y) {
        Some((&left, &right)) => left ^ right.rotate_left(7),
        None => 31,
    }
}

#[unsafe(no_mangle)]
pub fn after_filter(a: &[u32; 3]) -> u32 {
    let found = a.iter().copied().filter(|&x| x != 13).enumerate().nth(1);
    if let Some((i, x)) = found { x + i as u32 } else { 37 }
}

#[unsafe(no_mangle)]
pub fn observed_zip(a: &[u32; 3], b: &[u32; 3]) -> u32 {
    let mut state = 41u32;
    let pair = a
        .iter()
        .zip(b)
        .inspect(|&(&x, &y)| {
            state = state.rotate_left(9) ^ x ^ y;
        })
        .nth(1);
    match pair {
        Some((&x, &y)) => state ^ (x + y),
        None => state,
    }
}

#[unsafe(no_mangle)]
pub fn observed_last(a: &[u32; 3]) -> u32 {
    let mut state = 47u32;
    let pair = a
        .iter()
        .enumerate()
        .inspect(|&(i, &word)| {
            state = state.rotate_left(11) ^ (word + i as u32);
        })
        .last();
    match pair {
        Some((i, &word)) => state ^ word ^ i as u32,
        None => state,
    }
}

#[unsafe(no_mangle)]
pub fn mapped_pair(a: &[u32; 3]) -> u32 {
    let pair = a
        .iter()
        .enumerate()
        .find_map(|(i, &word)| if word < 53 { Some((i, word)) } else { None });
    match pair {
        Some((i, word)) => word ^ i as u32,
        None => 59,
    }
}

#[unsafe(no_mangle)]
pub fn dynamic_back(a: &[u32], b: &[u32], n: usize) -> u32 {
    match a.iter().zip(b).nth_back(n) {
        Some((&left, &right)) => left + right.rotate_left(13),
        None => 61,
    }
}

#[unsafe(no_mangle)]
pub fn reverse_callbacks(a: &[u32; 4]) -> u32 {
    let mut state = 67u32;
    let pair = a
        .iter()
        .enumerate()
        .inspect(|&(i, &word)| {
            state = state.rotate_left(15) + word + i as u32;
        })
        .nth_back(1);
    match pair {
        Some((i, _)) => state ^ i as u32,
        None => state,
    }
}
