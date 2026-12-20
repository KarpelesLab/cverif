#![no_std]

#[unsafe(no_mangle)]
pub fn prefix(s: &[u8]) -> &[u8] {
    s.trim_ascii_start()
}

#[unsafe(no_mangle)]
pub fn suffix(s: &str) -> &str {
    s.trim_ascii_end()
}

#[unsafe(no_mangle)]
pub fn words(s: &[u16]) -> &[u16] {
    let mut n = s.len();
    while n != 0 && s[n - 1] == 0 {
        n -= 1;
    }
    &s[..n]
}
