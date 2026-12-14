#![no_std]
#[unsafe(no_mangle)]
pub extern "C" fn boundary(s: &str, i: usize) -> bool {
    s.is_char_boundary(i)
}
#[unsafe(no_mangle)]
pub extern "C" fn leading(s: &str, i: usize) -> usize {
    if s.is_char_boundary(i) { (&s[..i]).len() } else { 99 }
}
#[unsafe(no_mangle)]
pub extern "C" fn trailing(s: &str, i: usize) -> usize {
    if s.is_char_boundary(i) { s[i..].len() } else { 99 }
}
#[unsafe(no_mangle)]
pub extern "C" fn rest(s: &str, i: usize) -> u8 {
    if s.is_char_boundary(i) {
        s[i..].as_bytes().first().copied().unwrap_or(0)
    } else {
        255
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn middle(s: &str, i: usize, j: usize) -> usize {
    if i <= j && s.is_char_boundary(i) && s.is_char_boundary(j) {
        s[i..j].len()
    } else {
        333
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn literal() -> usize {
    "x🦀!"[1..=4].len()
}
#[unsafe(no_mangle)]
pub extern "C" fn whole(s: &str) -> usize {
    let x = &s[..];
    x.len()
}
#[unsafe(no_mangle)]
pub extern "C" fn after_crab() -> u8 {
    let text = &"x🦀!"[5..];
    text.as_bytes()[0]
}
#[unsafe(no_mangle)]
pub extern "C" fn empty(s: &str) -> bool {
    (&s[s.len()..]).is_empty()
}
