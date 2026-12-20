#![no_std]

#[inline(never)]
fn repeat<T: Copy, const N: usize>(value: T) -> [T; N] {
    [value; N]
}

#[unsafe(no_mangle)]
pub fn read(offset: u32) -> u32 {
    let a: [u32; 4] = repeat(27);
    a[2] ^ offset
}

#[inline(never)]
fn choose<T>(x: T, y: T, flag: bool) -> T {
    if flag { x } else { y }
}

#[unsafe(no_mangle)]
pub fn pick(b: bool) -> u32 {
    choose(9, 4, b)
}
