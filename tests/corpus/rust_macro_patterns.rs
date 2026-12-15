#![no_std]

macro_rules! pick {
    ($value:expr, $p:pat $(if $guard:expr)? => $ok:expr, $other:expr) => {
        match $value {
            $p $(if $guard)? => $ok,
            _ => $other,
        }
    };
}

#[unsafe(no_mangle)]
pub fn guarded(x: u32) -> u32 {
    pick!(x.checked_add(5), Some(n) if n > 30 => n.rotate_left(7), 23)
}

#[unsafe(no_mangle)]
pub fn alternatives(x: u32) -> u32 {
    pick!(x, 5..=9 | 17 => x ^ 29, 47)
}

macro_rules! hits {
    ($value:expr; $($p:pat_param)|+ $(,)?) => {
        0u32 $( + matches!($value, $p) as u32 )+
    };
}

#[unsafe(no_mangle)]
pub fn overlap(x: u32) -> u32 {
    hits!(x; 1..=4 | 3..=6 | 3,)
}

macro_rules! project {
    ($p:pat = $value:expr => $out:expr) => {{
        let left = 7u32;
        let $p = $value;
        left + $out
    }};
}

#[unsafe(no_mangle)]
pub fn bind(x: u32) -> u32 {
    project!((left, right) = (x, 11u32) => left ^ right)
}

macro_rules! classify {
    (3) => {
        13u32
    };
    ($p:pat_param) => {
        19u32
    };
    ($t:tt) => {
        27u32
    };
}
macro_rules! via_tree {
    ($t:tt) => {
        classify!($t)
    };
}
macro_rules! forward {
    ($p:pat) => {
        via_tree!($p)
    };
}

#[unsafe(no_mangle)]
pub fn opaque() -> u32 {
    forward!(3) + forward!(4 | 5)
}

macro_rules! choose {
    ('static) => {
        2u32
    };
    ($life:lifetime) => {
        5u32
    };
    ($t:tt) => {
        11u32
    };
}
macro_rules! send_lifetime {
    ($life:lifetime) => {
        choose!($life)
    };
}

#[unsafe(no_mangle)]
pub fn transparent() -> u32 {
    send_lifetime!('static) + send_lifetime!('a) + choose!('a')
}

macro_rules! leave {
    ($dest:lifetime, $value:expr) => {
        'outer: {
            if $value != 0 { break $dest $value; }
            break 'outer 31u32;
        }
    };
}

#[unsafe(no_mangle)]
pub fn label(x: u32) -> u32 {
    'outer: {
        let y = leave!('outer, x);
        y ^ 9
    }
}
