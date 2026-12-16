#![no_std]

#[unsafe(no_mangle)]
pub fn command(s: &str) -> usize {
    match s.strip_prefix("GET ") {
        Some(rest) => rest.len(),
        None => usize::MAX,
    }
}

#[unsafe(no_mangle)]
pub fn extension(s: &str) -> u8 {
    match s.strip_suffix(".rs") {
        Some(stem) => stem.as_bytes().last().copied().unwrap_or(0),
        None => 255,
    }
}

#[unsafe(no_mangle)]
pub fn symbol(s: &str) -> usize {
    s.strip_prefix('猫').unwrap_or(s).len()
}

#[unsafe(no_mangle)]
pub fn payload(s: &[u8]) -> u8 {
    match s.strip_prefix(b"\x80\0") {
        Some(rest) => rest.first().copied().unwrap_or(0),
        None => 255,
    }
}

#[unsafe(no_mangle)]
pub fn trailer(s: &[u8; 4]) -> u8 {
    match s.strip_suffix(b"\r\n") {
        Some(body) => body[1],
        None => 255,
    }
}

#[unsafe(no_mangle)]
pub fn delimiters(s: &str) -> usize {
    let Some(s) = s.strip_prefix("[") else { return 0; };
    let Some(s) = s.strip_suffix("]") else { return 0; };
    s.len()
}
