#![no_std]

use core::cmp::Ordering::{self, Equal, Greater, Less};

#[unsafe(no_mangle)]
pub fn signed_order(x: i32, y: i32) -> Ordering {
    x.cmp(&y)
}

#[unsafe(no_mangle)]
pub fn unsigned_order(x: u64, y: u64) -> i8 {
    x.cmp(&y).reverse() as i8
}

#[unsafe(no_mangle)]
pub fn classify(x: u8) -> u32 {
    match x.cmp(&9) {
        Less => 29,
        Equal => 73,
        Greater => 4,
    }
}

#[unsafe(no_mangle)]
pub fn borrowed(a: &i16, b: &i16) -> bool {
    a.cmp(b).is_le()
}

#[unsafe(no_mangle)]
pub fn qualified(a: u32, b: u32) -> bool {
    core::cmp::Ord::cmp(&a, &b) == Ordering::Greater
}

#[unsafe(no_mangle)]
pub fn compare_order(a: Ordering, b: Ordering) -> bool {
    a < b
}

#[unsafe(no_mangle)]
pub fn to_byte(a: Ordering) -> u8 {
    match a {
        Ordering::Less => 1,
        Ordering::Equal => 9,
        Ordering::Greater => 2,
    }
}

#[unsafe(no_mangle)]
pub fn tie_break(a: i32, b: i32, c: u32, d: u32) -> i8 {
    a.cmp(&b).then_with(|| c.cmp(&d)) as i8
}

#[unsafe(no_mangle)]
pub fn eager(a: Ordering, out: &mut u32) -> i8 {
    a.then({ *out = 8; Less }) as i8
}

#[unsafe(no_mangle)]
pub fn lazy(a: Ordering, out: &mut u32) -> i8 {
    a.then_with(|| { *out = 12; Greater }) as i8
}

#[unsafe(no_mangle)]
pub fn partial(x: i32, y: i32) -> bool {
    x.partial_cmp(&y).unwrap_or(Equal).is_ne()
}

#[unsafe(no_mangle)]
pub fn borrowed_order(x: &Ordering) -> bool {
    x.reverse().is_ge()
}

#[unsafe(no_mangle)]
pub fn primitive_cmp(a: u16, b: u16) -> bool {
    u16::cmp(&a, &b).is_lt()
}

#[unsafe(no_mangle)]
pub fn prelude_cmp(a: char, b: char) -> bool {
    Ord::cmp(&a, &b).is_gt()
}

#[unsafe(no_mangle)]
pub fn signed_niche(a: Option<core::num::NonZeroI32>, b: Option<core::num::NonZeroI32>) -> i8 {
    a.cmp(&b) as i8
}
