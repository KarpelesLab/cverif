#![no_std]

#[unsafe(no_mangle)]
pub fn pair_ranges(p: (i32, u32)) -> u32 {
    match p {
        (..0, y) => y ^ 1,
        (x @ 0..=9, 0 | 12) if x != 4 => x as u32,
        (0..=9, _) => 13,
        (10.., y) => y ^ 14,
    }
}

#[unsafe(no_mangle)]
pub fn tuple_update(x: u8, y: u8) -> u8 {
    let mut p = (x, y);
    match &mut p {
        (0, b) => { *b ^= 9; }
        (a, b) => { *a ^= *b; }
    }
    p.0.wrapping_add(p.1)
}

#[unsafe(no_mangle)]
pub fn tuple_explicit(x: u32, y: u32) -> u32 {
    let mut p = (x, y);
    match p {
        (ref mut n @ 4.., m) => { *n ^= m; }
        _ => {}
    }
    p.0
}

#[unsafe(no_mangle)]
pub fn tuple_temporary(x: u32, y: u32) -> u32 {
    let p = (x, y);
    let z = match { p } {
        (ref mut n, m) => { *n ^= m; *n }
    };
    z ^ p.0
}

#[unsafe(no_mangle)]
pub fn tuple_nested(x: u8, y: i8, flag: bool) -> u8 {
    match (flag, (x, y)) {
        (true, (b'0'..=b'9', ..)) => 55,
        (_, (n, ..0)) => n ^ 42,
        (false, (n, _)) => n ^ 31,
        (true, (n, 0..)) => n,
    }
}

#[repr(u8)]
pub enum Bit {
    Empty,
    Value(u8),
}

#[unsafe(no_mangle)]
pub fn tuple_enum(b: Bit, flag: bool) -> u8 {
    match (b, flag) {
        (Bit::Empty, _) => 15,
        (Bit::Value(0), true) => 1,
        (Bit::Value(n @ 1..), true) => n,
        (Bit::Value(n), false) => n ^ 22,
    }
}

#[unsafe(no_mangle)]
pub fn tuple_order(mut x: u32, a: u32) -> u32 {
    match (x, { x ^= 7; x }, a) {
        (0, .., n) => n,
        (.., 0, n) => n ^ 3,
        (_, b, _) => b,
    }
}

#[unsafe(no_mangle)]
pub fn tuple_matches(x: u8, y: u8) -> bool {
    matches!((x, y), (1..=9, 2 | 7))
}

#[unsafe(no_mangle)]
pub fn tuple_guard(x: u32, y: u32) -> u32 {
    let mut p = (x, y);
    match p {
        (0, _) => 17,
        (_, _) if { p.1 ^= 19; x == 2 } => x,
        (_, n) => n,
    }
}
