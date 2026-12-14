#![no_std]

#[unsafe(no_mangle)]
pub extern "C" fn increment(word: &mut u32, delta: u32) {
    *word = (*word).wrapping_add(delta);
}

#[unsafe(no_mangle)]
pub extern "C" fn local(mut x: u32) -> u32 {
    let r = &mut x;
    *r ^= 0x12;
    x
}

#[unsafe(no_mangle)]
pub fn weighted(a: &[u16; 4]) -> u32 {
    (a[0] as u32).wrapping_add((a[3] as u32).wrapping_mul(7))
}

#[unsafe(no_mangle)]
pub fn select(a: &[u32; 8], i: usize) -> u32 {
    a[i & 7]
}

#[unsafe(no_mangle)]
pub fn guarded(a: &[u32; 4], i: usize) -> u32 {
    if i < a.len() { a[i] } else { 0 }
}

#[unsafe(no_mangle)]
pub fn set(a: &mut [u32; 2], x: u32) {
    a[1] = x;
}

#[unsafe(no_mangle)]
pub fn update(a: &mut [u32; 3], x: u32) -> u32 {
    let r = &mut a[2];
    *r ^= x;
    a[2]
}

#[unsafe(no_mangle)]
pub fn nbytes(a: &[u8]) -> usize {
    a.len()
}

#[unsafe(no_mangle)]
pub fn first(a: &[u32]) -> u32 {
    if a.is_empty() { 0 } else { a[0] }
}

#[unsafe(no_mangle)]
pub fn lookup(a: &[u32], i: usize) -> u32 {
    if i >= a.len() { return 3; }
    a[i]
}

#[unsafe(no_mangle)]
pub fn change(a: &mut [u16], i: usize) {
    if i < a.len() {
        a[i] ^= 0xab;
    }
}

#[unsafe(no_mangle)]
pub fn paired(a: &[u32], b: &[u32]) -> u32 {
    if a.len() > 1 && b.len() > 1 { a[1] ^ b[1] } else { 0 }
}

#[unsafe(no_mangle)]
pub fn pass(a: &[u32; 3]) -> u32 {
    first(a)
}
