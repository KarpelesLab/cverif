#![no_std]
#[unsafe(no_mangle)]
pub extern "C" fn prefix(s: &str, i: usize) -> bool {
    s.get(..i).is_some()
}
#[unsafe(no_mangle)]
pub extern "C" fn suffix(s: &str, i: usize) -> bool {
    s.get(i..).is_none()
}
#[unsafe(no_mangle)]
pub extern "C" fn between(s: &str, i: usize, j: usize) -> bool {
    s.get(i..j).is_some()
}
#[unsafe(no_mangle)]
pub extern "C" fn len(s: &str, i: usize) -> usize {
    s.get(..i).unwrap_or("-").len()
}
#[unsafe(no_mangle)]
pub extern "C" fn read(s: &str, i: usize) -> usize {
    s.get(i..).unwrap_or_default().len()
}
#[unsafe(no_mangle)]
pub extern "C" fn match_chars(s: &str, i: usize) -> usize {
    match s.get(..=i) {
        Some(text) => text.len(),
        None => 99,
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn choose(s: &str, i: usize) -> usize {
    if let Some(t) = s.get(i..) { t.len() } else { 33 }
}
#[unsafe(no_mangle)]
pub extern "C" fn local(s: &str, i: usize) -> usize {
    let value: Option<&str> = s.get(..i);
    if value.is_some() { value.unwrap().len() } else { 0 }
}
#[unsafe(no_mangle)]
pub extern "C" fn valid() -> usize {
    "x🦀!".get(..5).unwrap().len()
}
#[unsafe(no_mangle)]
pub extern "C" fn invalid() -> bool {
    "x🦀!".get(2..5).is_none()
}
#[unsafe(no_mangle)]
pub extern "C" fn over() -> bool {
    "x🦀!".get(..=usize::MAX).is_none()
}
#[unsafe(no_mangle)]
pub extern "C" fn maybe(k: bool) -> usize {
    let a: Option<&str> = if k { Some("yes") } else { None };
    a.unwrap_or("no").len()
}
#[unsafe(no_mangle)]
pub extern "C" fn reversed(s: &str) -> bool {
    s.get(5..2).is_none()
}
#[unsafe(no_mangle)]
pub extern "C" fn same() -> bool {
    "abc".get(2..=1).is_some()
}
#[unsafe(no_mangle)]
pub extern "C" fn first_byte(s: &str, i: usize) -> u8 {
    if let Some(t) = s.get(i..) {
        t.as_bytes().first().copied().unwrap_or(77)
    } else {
        99
    }
}
