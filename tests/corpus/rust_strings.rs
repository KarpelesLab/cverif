#![no_std]
#[unsafe(no_mangle)]
pub extern "C" fn bytes(s: &str) -> usize {
    s.len()
}
#[unsafe(no_mangle)]
pub extern "C" fn empty(s: &str) -> bool {
    s.is_empty()
}
#[unsafe(no_mangle)]
pub extern "C" fn first(s: &str) -> u8 {
    if s.is_empty() { 99 } else { s.as_bytes()[0] }
}
#[unsafe(no_mangle)]
pub extern "C" fn last(s: &str) -> u8 {
    s.as_bytes().last().copied().unwrap_or(32)
}
#[unsafe(no_mangle)]
pub extern "C" fn escaped() -> usize {
    "€🦀\n\t\x7f\u{1_F600}\0".len()
}
#[unsafe(no_mangle)]
pub extern "C" fn ordinary() -> u8 {
    "💻".as_bytes()[2]
}
#[unsafe(no_mangle)]
pub extern "C" fn raw() -> u8 {
    r###"a#"z"###.as_bytes()[2]
}
#[unsafe(no_mangle)]
pub extern "C" fn binary() -> u8 {
    b"a\xff\0\n"[1]
}
#[unsafe(no_mangle)]
pub extern "C" fn raw_binary() -> u8 {
    br#"\xFF"#[0]
}
#[unsafe(no_mangle)]
pub extern "C" fn nul() -> u8 {
    "a\0b".as_bytes()[2]
}
#[unsafe(no_mangle)]
pub extern "C" fn blank() -> bool {
    "".is_empty()
}
#[unsafe(no_mangle)]
pub extern "C" fn short() -> usize {
    let s: &[u8] = b"abc\0";
    s.len()
}
#[unsafe(no_mangle)]
pub extern "C" fn literal_array() -> u8 {
    let t: &[u8; 4] = b"0123";
    t[1]
}
#[unsafe(no_mangle)]
pub extern "C" fn multiline() -> usize {
    "A\
    \tB"
    .len()
}
#[unsafe(no_mangle)]
pub extern "C" fn local() -> usize {
    let text: &'static str = "a京\0";
    text.as_bytes().len()
}
#[unsafe(no_mangle)]
pub extern "C" fn word(s: &str) -> u8 {
    if s.len() == 4 { s.as_bytes()[2] } else { 0 }
}
