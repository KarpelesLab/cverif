#![no_std]

#[unsafe(no_mangle)]
pub fn original_pair(x: u32, y: u32) -> u32 {
    let mut pair = (x, y);
    let (ref a, ref mut b): (u32, u32) = pair;
    *b ^= (*a).rotate_left(7);
    pair.1
}

#[unsafe(no_mangle)]
pub fn update_pair(y: u8, x: u32) -> u32 {
    let mut pair = (y, x);
    let (a, b) = &mut pair;
    *b = x ^ (*a as u32);
    pair.1
}

#[unsafe(no_mangle)]
pub fn dereferenced_pair(x: u16, y: u16) -> u16 {
    let mut pair = (x, y);
    let p = &mut pair;
    let (ref mut lo, hi) = *p;
    *lo ^= hi;
    pair.0
}

#[unsafe(no_mangle)]
pub fn local_reference(x: u32, y: u32) -> u32 {
    let mut triple = (x, y, 19u32);
    let (head, .., tail) = &mut triple;
    *head = (*tail).wrapping_add(y);
    triple.0
}

#[unsafe(no_mangle)]
pub fn borrowed_triple(x: u32, y: u32, z: u32) -> u32 {
    let t = &(x, y, z);
    let &(a, .., ref c) = t;
    a ^ (*c).rotate_right(9)
}

#[unsafe(no_mangle)]
pub fn temporary_pair(mut x: u32) -> u32 {
    let (ref a, ref mut b) = (x, {
        x += 13;
        x
    });
    x ^= 1;
    *b ^= *a;
    *b ^ x.rotate_left(2)
}

#[unsafe(no_mangle)]
pub fn conditional_temporary(x: u32, y: u32) -> u32 {
    let (a, b) = &mut if x < y { (x, y) } else { (y, x) };
    *b ^= (*a).rotate_left(11);
    *b
}

fn two(x: u32, n: &mut u32) -> (u32, u32) {
    *n += 1;
    (x, *n)
}

#[unsafe(no_mangle)]
pub fn from_call(x: u32) -> u32 {
    let mut n = 0u32;
    let (ref a, ref mut b) = two(x, &mut n);
    *b ^= (*a).rotate_left(3);
    (*b).wrapping_add(n)
}

#[unsafe(no_mangle)]
pub fn value_block(x: u32, y: u32) -> u32 {
    let pair = (x, y);
    let (ref mut a, ref b) = { pair };
    *a = (*b).wrapping_add(23);
    pair.0 ^ *a
}

#[unsafe(no_mangle)]
pub fn borrowed_block(x: u32, y: u32) -> u32 {
    let pair = (x, y);
    let (a, b) = &mut { pair };
    *b = (*a).wrapping_add(31);
    pair.1 ^ *b
}
