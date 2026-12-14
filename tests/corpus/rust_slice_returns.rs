#![no_std]

#[unsafe(no_mangle)]
pub fn inside(a: &[u8; 6]) -> &[u8] {
    &a[1..4]
}

#[unsafe(no_mangle)]
pub fn words(a: &[u16]) -> &[u16] {
    if a.len() >= 2 {
        &a[2..]
    } else {
        a
    }
}

#[unsafe(no_mangle)]
pub fn empty(a: &[u32; 4]) -> &[u32] {
    &a[4..]
}

#[unsafe(no_mangle)]
pub fn update(a: &mut [u8; 4], value: u8) -> &mut [u8] {
    a[0] = value;
    &mut a[1..]
}

#[unsafe(no_mangle)]
pub fn choose<'a>(a: &'a [u8], b: &'a [u8], select: bool) -> &'a [u8] {
    if select { a } else { b }
}

#[unsafe(no_mangle)]
pub fn text(s: &str) -> &str {
    s
}

#[unsafe(no_mangle)]
pub fn bytes(s: &str) -> &[u8] {
    s.as_bytes()
}

#[unsafe(no_mangle)]
pub fn floats(a: &[f32; 8]) -> &[f32] {
    &a[3..7]
}

#[unsafe(no_mangle)]
pub fn greeting() -> &'static str {
    "hello"
}

#[unsafe(no_mangle)]
pub fn marker() -> &'static [u8] {
    b"wire"
}

#[inline(always)]
fn middle(a: &[u8; 4]) -> &[u8] {
    &a[1..3]
}

#[unsafe(no_mangle)]
pub fn middle_byte(a: &[u8; 4]) -> u8 {
    middle(a)[1]
}

#[unsafe(no_mangle)]
pub fn local(x: u8, y: u8) -> u8 {
    let data = [x, y, x, y];
    middle(&data)[0]
}

#[unsafe(no_mangle)]
pub fn prefix(a: &[u8; 4], n: usize) -> &[u8] {
    &a[..n & 3]
}

#[unsafe(no_mangle)]
pub fn indexed(a: &[u8; 4], index: usize) -> &[u8] {
    let n = a[index & 3] & 3;
    &a[..n as usize]
}

#[unsafe(no_mangle)]
pub fn by_data<'a>(key: &[u8], a: &'a [u8; 4]) -> &'a [u8] {
    if key.is_empty() {
        return a;
    }
    let n = a[(key[0] & 3) as usize] & 3;
    &a[..n as usize]
}
