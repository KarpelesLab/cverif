#![no_std]

#[unsafe(no_mangle)]
pub fn wide_owned(a: &[u128; 3]) -> u64 {
    let pair: [u128; 2] = a[1..].try_into().unwrap();
    (pair[0] >> 64) as u64 ^ pair[1] as u64
}

#[unsafe(no_mangle)]
pub fn wide_mut(a: &mut [i128; 3], value: i64) {
    let pair: &mut [i128; 2] = (&mut a[..2]).try_into().unwrap();
    pair[1] = value as i128;
}

#[unsafe(no_mangle)]
pub fn wide_fallback(a: &[u128]) -> u32 {
    <[u128; 1]>::try_from(a).unwrap_or([9u128])[0] as u32
}

#[unsafe(no_mangle)]
pub fn wide_return(a: &[u128]) -> &[u128] {
    if a.is_empty() { a } else { &a[1..] }
}

#[unsafe(no_mangle)]
pub fn text_prefix(s: &str, i: usize) -> &str {
    if s.is_char_boundary(i) { &s[..i] } else { s }
}

#[unsafe(no_mangle)]
pub fn text_suffix(s: &str, i: usize) -> &str {
    s.get(i..).unwrap_or(s)
}
