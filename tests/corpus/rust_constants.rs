#![no_std]

const MASK: u32 = 0x1234;

#[unsafe(no_mangle)]
pub fn before_item(x: u32) -> u32 {
    let y = x ^ TAG;
    const TAG: u32 = MASK ^ 5;
    const MASK: u32 = 17;
    y ^ crate::MASK
}

#[unsafe(no_mangle)]
pub fn const_pattern(x: u32) -> u32 {
    const MAX: u32 = 31;
    match x {
        MAX => 0,
        _ => x.wrapping_add(1),
    }
}

#[unsafe(no_mangle)]
pub fn definition_scope(x: u32) -> u32 {
    const N: u32 = 13;
    let rotate = || x.rotate_right(N);
    let y = {
        const N: u32 = 5;
        rotate() ^ N
    };
    y.wrapping_add(N)
}

macro_rules! length_in_bytes {
    ($ty:ty, $count:expr) => {{
        const SIZE: usize = core::mem::size_of::<$ty>();
        $count.wrapping_mul(SIZE)
    }};
}

#[unsafe(no_mangle)]
pub fn macro_sizes(x: usize, y: usize) -> usize {
    length_in_bytes!(u32, x) ^ length_in_bytes!(u16, y)
}

#[unsafe(no_mangle)]
pub fn constant_array(x: u8) -> usize {
    const N: usize = core::mem::size_of::<u64>();
    let a: [u8; N] = [x; N];
    a[N - 1] as usize ^ a.len()
}

#[unsafe(no_mangle)]
pub fn layout_assertions(x: usize) -> usize {
    const _: () = assert!(core::mem::align_of::<u32>() <= core::mem::align_of::<f32>());
    const _: () = {
        assert!(N == 4);
        assert!(core::mem::size_of::<[u32; 2]>() == 8);
    };
    const _: usize = N;
    const N: usize = core::mem::size_of::<u32>();
    x ^ N
}
