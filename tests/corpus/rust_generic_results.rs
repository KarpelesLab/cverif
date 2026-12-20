#![no_std]

#[inline(always)]
fn choose<T>(x: T, y: T, flag: bool) -> T {
    if flag { x } else { y }
}

#[inline(always)]
fn fill<T: Copy, const N: usize>(x: T) -> [T; N] {
    [x; N]
}

#[inline(never)]
pub fn table<T: Copy, const N: usize>(x: T, y: T, i: usize) -> [T; N] {
    let mut a: [T; N] = fill(x);
    a[i % N] = y;
    a
}

type Index = usize;

#[unsafe(no_mangle)]
pub fn test_choose(b: bool) -> Index {
    choose(11, 14, b)
}

#[unsafe(no_mangle)]
pub fn test_fill(x: u32) -> u32 {
    let a: [u32; 4] = fill::<u32, _>(x);
    a[2]
}

#[unsafe(no_mangle)]
pub fn test_array(x: u32, y: u32, i: usize) -> u32 {
    let a: [u32; 4] = table::<_, _>(x, y, i);
    a[2]
}

#[unsafe(no_mangle)]
pub fn test_return(b: bool) -> isize {
    return choose(5, 9, b);
}

#[unsafe(no_mangle)]
pub fn test_direct() -> [u16; 2] {
    fill(42)
}
