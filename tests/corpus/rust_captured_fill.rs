#![no_std]

#[unsafe(no_mangle)]
pub fn captured(dst: &mut [u8], x: u8) {
    dst.fill_with(|| x);
}

#[unsafe(no_mangle)]
pub fn moved(dst: &mut [u8], x: u8) {
    dst.fill_with(move || x.wrapping_add(3));
}

#[unsafe(no_mangle)]
pub fn last(dst: &mut [u8], x: u8) -> u8 {
    if dst.is_empty() {
        return 0;
    }
    dst.fill_with(|| x ^ 7);
    dst[dst.len() - 1]
}
