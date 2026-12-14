#![no_std]
#[unsafe(no_mangle)]
pub fn read(a: &[u8], i: usize) -> u8 {
    a[i]
}
#[unsafe(no_mangle)]
pub fn first(a: &[u8]) -> u8 {
    a[0]
}
#[unsafe(no_mangle)]
pub fn prefix(a: &[u8]) -> u16 {
    u16::from_le_bytes(a[..2].try_into().unwrap())
}
#[unsafe(no_mangle)]
pub fn guard(x: u32) -> u32 {
    assert!(x != 0);
    x
}
#[unsafe(no_mangle)]
pub fn equal(x: u32, y: u32) -> u32 {
    assert_eq!(x, y);
    x
}
#[unsafe(no_mangle)]
pub fn explicit(x: u32) -> u32 {
    if x == 3 {
        panic!("reserved")
    }
    x
}
#[unsafe(no_mangle)]
pub fn unwrap(x: u32) -> u32 {
    x.checked_add(1).unwrap()
}
#[unsafe(no_mangle)]
pub fn divide(x: i32, y: i32) -> i32 {
    x / y
}
#[unsafe(no_mangle)]
pub fn add(x: u32, y: u32) -> u32 {
    x + y
}
#[unsafe(no_mangle)]
pub fn shift(x: u32, y: u32) -> u32 {
    x << y
}
#[unsafe(no_mangle)]
pub fn copy(x: &mut [u8; 4], y: &[u8]) {
    x.copy_from_slice(y)
}
#[unsafe(no_mangle)]
pub fn before(x: &mut u32, y: u32) {
    *x = 7;
    assert!(y != 42);
}
#[unsafe(no_mangle)]
pub fn safe(x: u8) -> u8 {
    if x == 255 { 0 } else { x + 1 }
}
