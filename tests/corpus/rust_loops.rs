#![no_std]

#[unsafe(no_mangle)]
pub fn pick(a: u32, b: u32) -> u32 {
    loop {
        if a == 0 { break 42; }
        if b > a { break b; }
        break a.rotate_left(2)
    }
}

#[unsafe(no_mangle)]
pub fn exit_once(x: u32) -> u32 {
    let v = loop { break x.rotate_left(1) };
    v ^ x
}

#[unsafe(no_mangle)]
pub fn with_continue(mut x: u32) -> u32 {
    let mut i = 0u32;
    loop {
        if i == 4 { break; }
        i += 1;
        if i == 2 { continue; }
        x = x.wrapping_add(i);
    }
    x
}

#[unsafe(no_mangle)]
pub fn nested(x: u32) -> u32 {
    let a: u32 = loop {
        if x == 0 { break 3; }
        let b = loop {
            if x < 42 { break x; }
            break 5;
        };
        break b ^ x
    };
    a.wrapping_add(9)
}

#[unsafe(no_mangle)]
pub fn counted(mut x: u32) -> u32 {
    let mut n = 0u32;
    let result = loop {
        n += 1;
        x = x.rotate_left(n);
        if n == 3 { break x; }
    };
    result ^ n
}

#[unsafe(no_mangle)]
pub fn condition(x: u32, y: u32) -> u32 {
    let a = if x < y {
        loop {
            if x == 0 { break 1; }
            break y / x;
        }
    } else { x };
    a.rotate_right(2)
}

#[unsafe(no_mangle)]
pub fn iter_break(x: u32) -> u32 {
    loop {
        let mut y = x;
        for i in 0..3u32 {
            if y == 0 { break; }
            y ^= i;
        }
        break y
    }
}
