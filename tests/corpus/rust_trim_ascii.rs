#![no_std]

#[unsafe(no_mangle)]
pub fn command(s: &str) -> &str {
    if s.len() <= 4 { s.trim_ascii() } else { s }
}

#[unsafe(no_mangle)]
pub fn field(s: &[u8; 4]) -> &[u8] {
    s.trim_ascii()
}

#[unsafe(no_mangle)]
pub fn leading(s: &str) -> usize {
    s.trim_ascii_start().len()
}

#[unsafe(no_mangle)]
pub fn trailing(s: &[u8]) -> usize {
    s.trim_ascii_end().len()
}

#[unsafe(no_mangle)]
pub fn first(s: &[u8; 3]) -> u8 {
    s.trim_ascii_start().first().copied().unwrap_or(255)
}

#[unsafe(no_mangle)]
pub fn last(s: &str) -> u8 {
    s.trim_ascii_end().as_bytes().last().copied().unwrap_or(255)
}
