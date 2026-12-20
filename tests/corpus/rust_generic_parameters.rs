#![no_std]

type Slot = u32;

#[inline(always)]
fn choose<T>(left: T, right: T, flag: bool) -> T {
    if flag { left } else { right }
}

#[inline(never)]
pub fn repeat<T: Copy, const N: usize>(value: T) -> [T; N] {
    [value; N]
}

#[inline(always)]
fn make<const N: usize>() -> [usize; N] {
    [13; N]
}

mod inner {
    type Slot = usize;

    #[inline(always)]
    pub fn consume(x: Slot, y: u32) -> u32 {
        (x as u32).wrapping_add(y)
    }

    #[inline(always)]
    pub fn extract(a: [Slot; 4], offset: u32) -> u32 {
        (a[2] as u32) ^ offset
    }
}

#[inline(always)]
fn word(x: Slot) -> u32 {
    x.wrapping_add(1)
}

#[unsafe(no_mangle)]
pub fn nested_choice(b: bool, c: bool) -> u32 {
    inner::consume(choose(9, 4, b), choose(2, 5, c))
}

#[unsafe(no_mangle)]
pub fn nested_word(b: bool) -> u32 {
    word(choose::<_>(11, 13, b))
}

#[unsafe(no_mangle)]
pub fn nested_repeat(y: u32) -> u32 {
    inner::extract(repeat(27), y)
}

#[unsafe(no_mangle)]
pub fn nested_make(y: u32) -> u32 {
    inner::extract(make(), y)
}
