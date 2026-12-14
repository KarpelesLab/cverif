#![no_std]
#[unsafe(no_mangle)]
pub extern "C" fn eq(s: &str) -> bool {
    s == "GO"
}
#[unsafe(no_mangle)]
pub extern "C" fn ne(s: &str) -> bool {
    s != "猫"
}
#[unsafe(no_mangle)]
pub extern "C" fn eq4(s: &str) -> bool {
    "GO!!" == s
}
#[unsafe(no_mangle)]
pub extern "C" fn eqb(s: &[u8]) -> bool {
    s == b"\xff\n"
}
#[unsafe(no_mangle)]
pub extern "C" fn short(s: &str) -> bool {
    s == ""
}
#[unsafe(no_mangle)]
pub extern "C" fn prefix(s: &str) -> bool {
    s.starts_with("GET")
}
#[unsafe(no_mangle)]
pub extern "C" fn suffix(s: &str) -> bool {
    s.ends_with(".rs")
}
#[unsafe(no_mangle)]
pub extern "C" fn pre_char(s: &str) -> bool {
    s.starts_with('π')
}
#[unsafe(no_mangle)]
pub extern "C" fn suf_char(s: &str) -> bool {
    s.ends_with('A')
}
#[unsafe(no_mangle)]
pub extern "C" fn pre_byte(s: &[u8]) -> bool {
    s.starts_with(b"\xFA")
}
#[unsafe(no_mangle)]
pub extern "C" fn suf_byte(s: &[u8]) -> bool {
    s.ends_with(b"\r\n")
}
#[unsafe(no_mangle)]
pub extern "C" fn bounded(s: &[u8]) -> bool {
    if s.len() == 2 { s.is_ascii() } else { false }
}
#[unsafe(no_mangle)]
pub extern "C" fn both(a: &str, b: &str) -> bool {
    if a.len() == 1 && b.len() == 1 { a == b } else { false }
}
#[unsafe(no_mangle)]
pub extern "C" fn fold(s: &str) -> bool {
    s.eq_ignore_ascii_case("aZ")
}
#[unsafe(no_mangle)]
pub extern "C" fn fold_byte(s: &[u8]) -> bool {
    s.eq_ignore_ascii_case(b"OK")
}
#[unsafe(no_mangle)]
pub extern "C" fn arrays(a: &[u8; 3], b: &[u8; 3]) -> bool {
    a == b
}
