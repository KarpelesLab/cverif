#![no_std]

#[unsafe(no_mangle)]
pub fn next_words(dst: &mut [u32; 4], mut n: u32) -> u32 {
    dst.fill_with(|| {
        n = n.wrapping_add(3);
        n
    });
    n
}

#[unsafe(no_mangle)]
pub fn sequence(dst: &mut [u16; 6], mut n: u16) {
    let next = || {
        n = n.wrapping_sub(5);
        n
    };
    dst[1..5].fill_with(next);
}

#[unsafe(no_mangle)]
pub fn copied(dst: &mut [u8; 3], mut n: u8) -> u8 {
    let mut next = move || {
        n = n.wrapping_add(1);
        n
    };
    dst.fill_with(next);
    next()
}

#[unsafe(no_mangle)]
pub fn window(dst: &mut [u8], mut n: u8) -> u8 {
    if dst.len() <= 5 {
        dst.fill_with(|| {
            n = n.wrapping_add(2);
            n
        });
    }
    n
}

#[unsafe(no_mangle)]
pub fn empty(dst: &mut [u32; 2], mut n: u32) -> u32 {
    dst[1..1].fill_with(|| {
        n ^= 4;
        n
    });
    n
}

#[unsafe(no_mangle)]
pub fn local(mut n: u32) -> u32 {
    let mut dst = [0; 4];
    dst.fill_with(|| {
        n = n.rotate_left(8);
        n
    });
    dst[0] ^ dst[3]
}

#[unsafe(no_mangle)]
pub fn toggle(dst: &mut [bool; 3], mut n: bool) {
    dst.fill_with(|| {
        n = !n;
        n
    });
}

#[unsafe(no_mangle)]
pub fn update_counter(dst: &mut [u32; 4], out: &mut u32) {
    dst.fill_with(|| {
        *out = (*out).wrapping_add(2);
        *out
    });
}

#[unsafe(no_mangle)]
pub fn timestamps(dst: &mut [u64; 2], mut n: u64) {
    dst.fill_with(|| {
        n = n.wrapping_add(17);
        n
    });
}

#[unsafe(no_mangle)]
pub fn rotate(dst: &mut [u128; 2], mut n: u128) {
    dst.fill_with(|| {
        n = n.rotate_left(32);
        n
    });
}

#[unsafe(no_mangle)]
pub fn ordered(dst: &mut [u32; 4], mut n: u32) -> u32 {
    dst[{
        n = n.wrapping_add(2);
        1
    }..3]
        .fill_with(move || {
            n = n.wrapping_add(8);
            n
        });
    n
}

#[unsafe(no_mangle)]
pub fn skip_zero(dst: &mut [u32; 4], mut n: u32) -> u32 {
    dst.fill_with(|| {
        n = n.wrapping_add(1);
        if n == 0 {
            return 10;
        }
        n
    });
    n
}

#[unsafe(no_mangle)]
pub fn inferred_range(mut n: u16) -> u16 {
    let mut a = [0; 4];
    a[{
        n = n.wrapping_add(9);
        1
    }..]
        .fill_with(|| {
            n = n.wrapping_add(13);
            n
        });
    a[3] ^ a[0]
}

#[unsafe(no_mangle)]
pub fn inferred_fill(mut n: u8) -> u32 {
    let mut a = [0; 4];
    a[1..3].fill({
        n = n.wrapping_add(19);
        n
    });
    u32::from_le_bytes(a) ^ n as u32
}
