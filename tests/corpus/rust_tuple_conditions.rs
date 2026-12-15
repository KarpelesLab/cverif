#![no_std]

#[unsafe(no_mangle)]
pub fn tuple_branch(mut x: u32, code: u32) -> u32 {
    let n = if let (0..=3, n, 8 | 17) = (x, { x ^= 11; x }, code) {
        n ^ 1
    } else {
        x ^ 2
    };
    n.wrapping_add(x)
}

#[unsafe(no_mangle)]
pub fn tuple_early(x: &mut u32, y: u32) -> u32 {
    let (0..=4, n, .., false) = (*x, { *x ^= 3; *x }, y, y == 0) else {
        return *x ^ 7;
    };
    *x ^= y;
    n ^ 21
}

#[unsafe(no_mangle)]
pub fn tuple_shadow(x: u8, y: u8, flag: bool) -> u8 {
    let (true, x) = (flag, y) else { return x ^ 13 };
    x ^ 129
}

#[repr(u8)]
pub enum Message {
    Blank,
    Value(u8),
    Flag(bool),
}

const LIMIT: u8 = 42;

#[unsafe(no_mangle)]
pub fn tuple_nested_let(v: Message, code: u8, flag: bool) -> u8 {
    if let (true, (Message::Value(n @ 1..=LIMIT), 0 | 7)) = (flag, (v, code)) {
        n ^ code
    } else {
        19
    }
}

#[unsafe(no_mangle)]
pub fn tuple_message(v: Message, x: u8) -> u8 {
    let (Message::Flag(true), n) = (v, x) else { return 12 };
    n ^ 33
}

#[unsafe(no_mangle)]
pub fn tuple_implicit(x: u32, y: u32) -> u32 {
    let mut p = (x, y);
    let (0..=5, n) = &mut p else { return x };
    *n ^= 17;
    p.1
}

#[unsafe(no_mangle)]
pub fn tuple_ref(mut p: (u32, u32)) -> u32 {
    if let (n @ 1..=4, ref mut m) = p {
        *m ^= n;
    }
    p.1
}

#[unsafe(no_mangle)]
pub fn tuple_ref_copy(p: (u32, u32)) -> u32 {
    if let (3, ref mut n) = { p } {
        *n ^= 22;
        *n ^ p.1
    } else {
        p.0
    }
}

#[unsafe(no_mangle)]
pub fn tuple_ref_pattern(p: (u8, u8)) -> u8 {
    let &(11, y) = &p else { return p.0 };
    y ^ 23
}

#[unsafe(no_mangle)]
pub fn tuple_typed(tag: u8) -> u32 {
    let (0, n): (u8, u32) = (tag, 123) else { return 99 };
    n
}

#[unsafe(no_mangle)]
pub fn tuple_iteration(x: u32) -> u32 {
    let mut y = 0u32;
    for i in 0..3u32 {
        let (true, n) = (i != x, i) else { continue };
        y ^= n;
    }
    y
}

#[unsafe(no_mangle)]
pub fn tuple_while(mut x: u32, flag: bool) -> u32 {
    while let (n @ 1..=3, true) = (x, flag) {
        x = n.wrapping_sub(1);
    }
    x
}

#[unsafe(no_mangle)]
pub fn tuple_overflow(x: u32, y: u32) -> u32 {
    let (sum, false) = x.overflowing_add(y) else { return 0 };
    sum
}

#[unsafe(no_mangle)]
pub fn tuple_single(x: u8) -> u8 {
    if let (n @ 1..=7,) = (x,) { n } else { 9 }
}
