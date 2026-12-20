#![no_std]

#[unsafe(no_mangle)]
pub fn paint(dst: &mut [u8], x: u8) {
    dst.fill(x);
}

#[unsafe(no_mangle)]
pub fn clear(dst: &mut [u32]) {
    dst.fill(0);
}

#[unsafe(no_mangle)]
pub fn ones(dst: &mut [u16]) {
    dst.fill(0xffff);
}

#[unsafe(no_mangle)]
pub fn quarters(dst: &mut [u32]) {
    dst.fill(0x41414141);
}

#[unsafe(no_mangle)]
pub fn wide(dst: &mut [u128]) {
    dst.fill(0);
}

#[unsafe(no_mangle)]
pub fn raw_bytes(dst: &mut [u64], x: u8) {
    unsafe { dst.as_mut_ptr().write_bytes(x, dst.len()) }
}

#[unsafe(no_mangle)]
pub fn marker(dst: &mut [u8]) -> u8 {
    if !dst.is_empty() {
        dst.fill(42);
        return dst[0];
    }
    0
}

#[unsafe(no_mangle)]
pub fn generated(dst: &mut [u8]) {
    dst.fill_with(|| 0x5a);
}
