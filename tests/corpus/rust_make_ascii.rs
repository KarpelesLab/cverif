#![no_std]

#[unsafe(no_mangle)]
pub fn text(s: &mut str) {
    s.make_ascii_uppercase();
}

#[unsafe(no_mangle)]
pub fn bytes(s: &mut [u8]) {
    s.make_ascii_lowercase();
}

#[unsafe(no_mangle)]
pub fn field(s: &mut [u8; 5]) {
    s.make_ascii_uppercase();
}

#[unsafe(no_mangle)]
pub fn letter(c: &mut char) {
    c.make_ascii_lowercase();
}

#[unsafe(no_mangle)]
pub fn octet(mut c: u8) -> u8 {
    c.make_ascii_uppercase();
    c
}

#[unsafe(no_mangle)]
pub fn local(mut c: char) -> char {
    c.make_ascii_uppercase();
    c
}

#[unsafe(no_mangle)]
pub fn subrange(s: &mut [u8; 6]) {
    s[1..5].make_ascii_lowercase();
}
