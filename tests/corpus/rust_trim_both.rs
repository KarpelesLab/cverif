#![no_std]

#[unsafe(no_mangle)]
pub fn text(s: &str) -> &str {
    s.trim_ascii()
}

#[unsafe(no_mangle)]
pub fn bytes(s: &[u8]) -> &[u8] {
    s.trim_ascii()
}

#[unsafe(no_mangle)]
pub fn count(s: &[u8]) -> usize {
    s.trim_ascii().len()
}
