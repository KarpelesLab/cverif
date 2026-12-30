#![no_std]

#[unsafe(no_mangle)]
pub fn truncate_str(s: &str, max_bytes: usize) -> &str {
    let mut len = core::cmp::min(s.len(), max_bytes);
    while !s.is_char_boundary(len) {
        len -= 1;
    }
    &s[..len]
}

#[unsafe(no_mangle)]
pub fn advance(s: &str, start: usize) -> usize {
    let mut i = core::cmp::min(s.len(), start);
    while !s.is_char_boundary(i) {
        i += 1;
    }
    i
}
