#![no_std]

#[unsafe(no_mangle)]
pub fn make_pair(x: u32, y: u32) -> (u32, u32) {
    (x ^ y, y.wrapping_sub(x))
}

#[unsafe(no_mangle)]
pub fn literal_pair(x: u32) -> (i32, u32) {
    if x == 0 { (-1, 7) } else { (x as i32, 9) }
}

#[unsafe(no_mangle)]
pub fn receive_pair(x: (u32, i32)) -> i32 {
    let (a, b) = x;
    (a as i32).wrapping_sub(b)
}

#[unsafe(no_mangle)]
pub fn shuffle_pair(x: (u32, i32), y: u32) -> (i32, u32) {
    (x.1.wrapping_add(1), x.0 ^ y)
}

#[unsafe(no_mangle)]
pub fn pair_straddles_stack(a: u32, b: u32, c: u32, pair: (u32, u32)) -> (u32, u32) {
    (a ^ b ^ pair.0, c.wrapping_add(pair.1))
}

#[unsafe(no_mangle)]
pub fn combine_pairs(x: (u32, u32), y: (u32, u32)) -> (u32, u32) {
    let p: (u32, u32) = (x.0 ^ y.1, 4);
    (p.0, x.1.wrapping_sub(y.0) ^ p.1)
}

#[unsafe(no_mangle)]
pub fn wide_add(a: u64, b: u64) -> u64 {
    a.wrapping_add(b)
}

#[unsafe(no_mangle)]
pub fn wide_alignment(a: u32, b: i64, c: i32) -> i64 {
    (a as i64 ^ b).wrapping_add(c as i64)
}

#[unsafe(no_mangle)]
pub fn stack_wide(a: u64, b: u32, c: u64) -> u64 {
    a.wrapping_sub(c) ^ b as u64
}
