#![no_std]

#[unsafe(no_mangle)]
pub fn read_middle(a: &[u32; 5]) -> u32 {
    let [first, mid @ .., last] = a;
    *first ^ mid[1].rotate_left(3) ^ *last
}

#[unsafe(no_mangle)]
pub fn update_middle(a: &mut [u32; 5]) {
    let [first, mid @ .., last] = a;
    mid[0] = *first ^ *last;
    mid[2] += 7;
}

#[unsafe(no_mangle)]
pub fn update_local(x: u32, y: u32) -> u32 {
    let mut values = [x, y, x, y];
    let [_, ref mut rest @ ..] = values;
    rest[0] += 11;
    values[1]
}

#[unsafe(no_mangle)]
pub fn copy_middle(x: u32, y: u32) -> u32 {
    let values = [x, y, x, y];
    let [_, mut rest @ .., _] = values;
    rest[0] += 17;
    values[1] ^ rest[0] ^ rest[1]
}

#[unsafe(no_mangle)]
pub fn empty_middle(a: &[u32; 2]) -> usize {
    let [_, empty @ .., _] = a;
    empty.len()
}
