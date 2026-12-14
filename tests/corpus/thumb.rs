#![no_std]

#[unsafe(no_mangle)]
pub extern "C" fn mix(x: u32, y: u32) -> u32 {
    let v = x.rotate_left(7) ^ y;
    v.wrapping_add(0x1234_5678)
}

#[unsafe(no_mangle)]
pub extern "C" fn choose(x: i32, y: i32) -> i32 {
    if x < y { x } else { y }
}

#[unsafe(no_mangle)]
pub extern "C" fn narrow(x: i8, y: i8) -> i32 {
    x.wrapping_add(y) as i32
}

#[unsafe(no_mangle)]
pub extern "C" fn blend(mut x: u32) -> u32 {
    x ^= x >> 7;
    x & 0x00ff_00ff
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn store(p: *mut u32, x: u32) {
    unsafe { *p.add(1) = x }
}

#[unsafe(export_name = "twice")]
#[inline(never)]
pub extern "C" fn double(x: u32) -> u32 {
    x.wrapping_mul(2)
}

#[unsafe(no_mangle)]
pub extern "C" fn call_twice(x: u32) -> u32 {
    double(x ^ 77).wrapping_add(3)
}

#[unsafe(no_mangle)]
pub extern "C" fn sign(x: i16) -> i64 {
    x as i64
}

#[unsafe(no_mangle)]
pub extern "C" fn reverse(x: u64) -> u64 {
    x.swap_bytes()
}

#[unsafe(no_mangle)]
pub extern "C" fn abs_delta(x: u32, y: u32) -> u32 {
    let d = if x > y { x - y } else { y - x };
    d
}

#[inline(never)]
pub fn fold_word(x: u32) -> u32 {
    x ^ x.rotate_right(13)
}

#[unsafe(no_mangle)]
pub extern "C" fn fold_and_add(x: u32) -> u32 {
    fold_word(x).wrapping_add(17)
}

#[unsafe(no_mangle)]
pub extern "C" fn pair(x: u32) -> u32 {
    match x {
        0 => 4,
        2 | 3 => 7,
        _ => x.rotate_left(2),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn run_bit(x: u32) -> u32 {
    let mut v = 0u32;
    for i in 0u32..4 {
        v ^= x.rotate_right(i);
    }
    v
}
