#![no_std]

#[unsafe(no_mangle)]
pub fn bytes(a: &mut [u8; 3]) {
    a.rotate_left(1);
}

#[unsafe(no_mangle)]
pub fn words(w: &mut [u32; 4]) {
    w.rotate_right(1);
}

#[unsafe(no_mangle)]
pub fn middle(a: &mut [u16; 6]) {
    a[1..5].rotate_right(2);
}

#[unsafe(no_mangle)]
pub fn wide(w: &mut [u128; 3]) {
    w.rotate_left(2);
}

#[unsafe(no_mangle)]
pub fn doublewords(a: &mut [u64; 5]) {
    a.rotate_left(3);
}

#[unsafe(no_mangle)]
pub fn short(a: &mut [u8], n: usize) {
    if a.len() <= 5 && n <= a.len() {
        a.rotate_left(n);
    }
}

#[unsafe(no_mangle)]
pub fn bounded(a: &mut [u32; 4], n: usize) {
    if n <= 4 {
        a.rotate_right(n);
    }
}

#[unsafe(no_mangle)]
pub fn halves(a: &mut [u16]) {
    if a.len() == 4 {
        a.rotate_left(2);
    }
}

#[unsafe(no_mangle)]
pub fn once(a: &mut [u8; 4], i: &mut usize) {
    a.rotate_left({
        *i = (*i).wrapping_add(1);
        *i & 3
    });
}
