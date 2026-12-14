#![no_std]

#[unsafe(no_mangle)]
pub fn sum_words(a: &[u32; 4]) -> u32 {
    a.iter().sum::<u32>()
}

#[unsafe(no_mangle)]
pub fn product_words(a: &[u32; 3]) -> u32 {
    a.iter().copied().product()
}

#[unsafe(no_mangle)]
pub fn count_windows(a: &[u8]) -> usize {
    a.windows(3).skip(2).count()
}

#[unsafe(no_mangle)]
pub fn reduce_words(a: &[u32; 3], x: u32) -> u32 {
    a.iter().fold(x, |acc, &word| acc.rotate_left(5) ^ word)
}

#[unsafe(no_mangle)]
pub fn reduce_backwards(a: &[u32; 4]) -> u32 {
    a.iter().copied().rfold(7u32, |acc, word| acc.rotate_left(3) ^ word)
}

#[unsafe(no_mangle)]
pub fn byte_sum(s: &str) -> u32 {
    s.bytes().take(3).fold(0u32, |acc, b| acc + b as u32)
}

#[unsafe(no_mangle)]
pub fn any_large(a: &[u32; 3], threshold: u32) -> bool {
    a.iter().any(|&v| v > threshold)
}

#[unsafe(no_mangle)]
pub fn all_nonzero(a: &[u32; 3]) -> bool {
    a.iter().copied().all(|v| v != 0)
}

#[unsafe(no_mangle)]
pub fn count_probes(a: &[u32; 4]) -> u32 {
    let mut probes = 0u32;
    let found = a.iter().any(|&v| {
        probes += 1;
        v == 9
    });
    probes ^ ((found as u32) << 8)
}

#[unsafe(no_mangle)]
pub fn visit_items(a: &mut [u32; 3], mask: u32) {
    a.iter_mut().for_each(|word| { *word ^= mask; });
}

#[unsafe(no_mangle)]
pub fn local_predicate(a: &[u32; 4], mask: u32) -> bool {
    let matches = move |word: u32| (word & mask) == 1;
    a.iter().copied().skip(1).any(matches)
}

#[unsafe(no_mangle)]
pub fn sum_in_expr(a: &[u32; 3]) -> u32 {
    7u32.wrapping_add(a.iter().sum())
}

#[unsafe(no_mangle)]
pub fn lookup_nth(a: &[u32; 4], n: usize) -> u32 {
    a.iter().nth(n).copied().unwrap_or(13)
}

#[unsafe(no_mangle)]
pub fn lookup_tail(a: &[u32; 5], n: usize) -> u32 {
    a.iter().copied().nth_back(n).unwrap_or(17)
}

#[unsafe(no_mangle)]
pub fn select_next(a: &mut [u32; 4], v: u32) {
    if let Some(dst) = a.iter_mut().skip(1).next() {
        *dst = v ^ 19;
    }
}

#[unsafe(no_mangle)]
pub fn select_back(a: &[u32]) -> u32 {
    a.iter().next_back().copied().unwrap_or(23)
}

#[unsafe(no_mangle)]
pub fn last_byte(a: &str) -> u32 {
    a.bytes().last().unwrap_or(27) as u32
}

#[unsafe(no_mangle)]
pub fn find_first(a: &[u32; 4], x: u32) -> usize {
    a.iter().position(|&v| v == x).unwrap_or(31)
}

#[unsafe(no_mangle)]
pub fn find_last(a: &[u32; 4], x: u32) -> usize {
    a.iter().copied().rposition(|v| v == x).unwrap_or(35)
}

#[unsafe(no_mangle)]
pub fn find_transformed(a: &[u32; 5], x: u32) -> usize {
    a.iter().rev().skip(1).rposition(|&v| v < x).unwrap_or(39)
}

#[unsafe(no_mangle)]
pub fn range_count(n: u32) -> usize {
    (3u32..n).step_by(2).count()
}

#[unsafe(no_mangle)]
pub fn range_fold(x: u32) -> u32 {
    (1u32..5).rev().fold(x, |v, n| v.rotate_left(3) ^ n)
}

#[unsafe(no_mangle)]
pub fn range_sum() -> u32 {
    (2..6).sum::<u32>()
}

#[unsafe(no_mangle)]
pub fn range_last(x: i32) -> i32 {
    (-7i32..x).last().unwrap_or(42)
}

#[unsafe(no_mangle)]
pub fn range_position(x: u32) -> usize {
    (1u32..5).position(|v| v == x).unwrap_or(8)
}

#[unsafe(no_mangle)]
pub fn mapped_words(a:&[u32; 3]) -> u32 {
    a.iter().map(|&v| v.rotate_left(7)).sum()
}

#[unsafe(no_mangle)]
pub fn filtered_words(a:&[u32; 4]) -> u32 {
    a.iter().copied().filter(|&v| v < 7).sum()
}

#[unsafe(no_mangle)]
pub fn filtered_position(a:&[u32; 4]) -> usize {
    a.iter().copied().filter(|&v| v != 3).position(|w| w == 7).unwrap_or(12)
}

#[unsafe(no_mangle)]
pub fn optional_words(a:&[u32; 3]) -> u32 {
    a.iter().filter_map(|&v| v.checked_add(2)).sum()
}

#[unsafe(no_mangle)]
pub fn mapped_count(a:&[u32; 3]) -> u32 {
    let mut check = 1u32;
    let n = a.iter().map(|&word| {
        check ^= word.rotate_left(13);
        word
    }).count();
    check ^ (n as u32)
}

#[unsafe(no_mangle)]
pub fn inspect_hits(a:&[u32; 3]) -> u32 {
    let mut x = 0u32;
    let _ = a.iter().copied().inspect(|&v| { x ^= v; }).any(|v| v == 32);
    x
}

#[unsafe(no_mangle)]
pub fn transformed_loop(a:&[u32; 2]) -> u32 {
    let mut x = 1u32;
    for word in a.iter().map(|&v| v.rotate_left(9)).filter(|&w| w < 33).rev() {
        x = x.rotate_left(3) ^ word;
    }
    x
}

#[unsafe(no_mangle)]
pub fn transformed_range(v:u32) -> u32 {
    (1u32..4).map(|i| v.rotate_left(i)).fold(2u32, |x, y| x ^ y)
}

#[unsafe(no_mangle)]
pub fn borrowed_filter(a:&[u32; 4]) -> usize {
    a.iter().filter(|v| **v == 59).count()
}

#[unsafe(no_mangle)]
pub fn destructured_filter(a:&[u32; 3]) -> u32 {
    a.iter().filter(|&&v| v < 61).copied().sum()
}

#[unsafe(no_mangle)]
pub fn partially_borrowed(a:&[u32; 3]) -> usize {
    a.iter().filter(|&v| *v == 65).count()
}

#[unsafe(no_mangle)]
pub fn separate_move_copy(mut x: u32, a: &[u32; 2]) -> u32 {
    let mut f = move |v: u32| { x ^= v; x };
    let sum: u32 = a.iter().copied().map(f).sum();
    sum ^ f(71)
}

#[unsafe(no_mangle)]
pub fn matching_word(a: &[u32; 3]) -> u32 {
    a.iter().find(|&&word| word > 76).copied().unwrap_or(75)
}

#[unsafe(no_mangle)]
pub fn matching_back(a: &[u32; 3]) -> u32 {
    a.iter().copied().rfind(|&word| word < 79).unwrap_or(77)
}

#[unsafe(no_mangle)]
pub fn first_valid(a: &[u32; 3]) -> u32 {
    a.iter().find_map(|&word| word.checked_sub(83)).unwrap_or(81)
}

#[unsafe(no_mangle)]
pub fn smallest(a: &[i32; 3]) -> i32 {
    a.iter().copied().min().unwrap_or(-87)
}

#[unsafe(no_mangle)]
pub fn greatest(a: &[u32; 3]) -> u32 {
    a.iter().max().copied().unwrap_or(89)
}

#[unsafe(no_mangle)]
pub fn matching_nth(a: &[u32; 3]) -> u32 {
    a.iter().filter(|&&x| x < 91).nth(1).copied().unwrap_or(93)
}

#[unsafe(no_mangle)]
pub fn mapping_last(a: &[u32; 3]) -> u32 {
    let mut acc = 96u32;
    a.iter().map(|&x| { acc = acc.rotate_left(5) ^ x; acc }).last().unwrap_or(97)
}

#[unsafe(no_mangle)]
pub fn mapped_back(a: &[u32; 3]) -> u32 {
    let mut probes = 0u32;
    let last = a.iter().map(|&x| { probes += 1; x }).nth_back(1).unwrap_or(99);
    last ^ (probes << 3)
}

#[unsafe(no_mangle)]
pub fn skip_till(a: &[u32; 3]) -> u32 {
    a.iter().copied().skip_while(|&v| v < 102).sum()
}

#[unsafe(no_mangle)]
pub fn take_till(a: &[u32; 3]) -> u32 {
    a.iter().take_while(|&&v| v != 103).copied().sum()
}

#[unsafe(no_mangle)]
pub fn map_till(a: &[u32; 3]) -> u32 {
    a.iter().map_while(|&v| v.checked_sub(105)).sum()
}

#[unsafe(no_mangle)]
pub fn take_after_filter(a: &[u32; 3]) -> u32 {
    a.iter().filter(|&&x| x < 106).take(1).copied().sum()
}

#[unsafe(no_mangle)]
pub fn skip_after_filter(a: &[u32; 3]) -> usize {
    a.iter().copied().filter(|&x| x != 107).skip(1).count()
}

#[unsafe(no_mangle)]
pub fn map_skip_take(a: &[u32; 4]) -> u32 {
    let mut n = 0u32;
    let result = a.iter().map(|&x| { n += 1; x }).skip(1).take(2).fold(0u32, |acc, v| acc ^ v);
    result ^ (n << 9)
}

#[unsafe(no_mangle)]
pub fn filtered_indices(a: &[u32; 3]) -> u32 {
    let mut n = 0u32;
    for (i, &word) in a.iter().filter(|&&v| v != 111).enumerate() {
        n += word ^ (i as u32);
    }
    n
}

#[unsafe(no_mangle)]
pub fn mapped_indices(a: &[u32; 3]) -> u32 {
    let mut n = 0u32;
    for (i, word) in a.iter().map(|&x| x.rotate_left(13)).enumerate().rev() {
        n = n.rotate_left(4) ^ word ^ (i as u32);
    }
    n
}

#[unsafe(no_mangle)]
pub fn limited_indices(a: &[u32; 3]) -> u32 {
    let mut n = 0u32;
    for (i, word) in a.iter().filter_map(|&x| x.checked_sub(112)).enumerate().take(2) {
        n = word + (i as u32);
    }
    n
}

#[unsafe(no_mangle)]
pub fn reversed_indices(a: &[u32; 3]) -> u32 {
    let mut n = 0u32;
    for (i, word) in a.iter().copied().map(|x| x ^ 113).rev().enumerate() {
        n = n.rotate_left(3) ^ (word + (i as u32));
    }
    n
}

#[unsafe(no_mangle)]
pub fn stepped_map(a: &[u32; 4]) -> u32 {
    let mut calls = 0u32;
    let mut n = 0u32;
    for word in a.iter().map(|&x| { calls += 1; x ^ 114 }).step_by(2) {
        n = n.rotate_left(3) ^ word;
    }
    n + calls
}

#[unsafe(no_mangle)]
pub fn stepped_filter(a: &[u32; 3]) -> u32 {
    let mut n = 0u32;
    for &word in a.iter().filter(|&&x| x != 115).step_by(2) {
        n += word;
    }
    n
}

#[unsafe(no_mangle)]
pub fn stepped_indices(a: &[u32; 4]) -> u32 {
    let mut n = 0u32;
    for (i, word) in a.iter().map(|&x| x + 116).enumerate().step_by(2) {
        n ^= word + (i as u32);
    }
    n
}
