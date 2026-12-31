#![no_std]

macro_rules! invoke {
    ($f:expr) => {
        $f()
    };
    ($f:expr, $x:expr) => {
        $f($x)
    };
    ($f:expr, $x:expr, $y:expr) => {
        $f($x, $y)
    };
}

#[unsafe(no_mangle)]
pub fn pair(x: u32, y: u32) -> u32 {
    invoke!(|a: u32, b: u32| a ^ b, x, y)
}

#[unsafe(no_mangle)]
pub fn captured(x: u32) -> u32 {
    invoke!(move || x.rotate_left(3))
}

#[unsafe(no_mangle)]
pub fn typed(x: u32) -> u32 {
    invoke!(|a: u32| -> u32 { a.wrapping_add(7) }, x)
}

macro_rules! select {
    ($a:expr, $b:expr) => {
        $a ^ $b
    };
    ($a:expr) => {
        $a
    };
}

fn first<T, U>(a: T, _b: U) -> T {
    a
}

#[unsafe(no_mangle)]
pub fn generic(x: u32) -> u32 {
    select!(first::<u32, u8>(x, 0), 17)
}

#[unsafe(no_mangle)]
pub fn nested(x: usize) -> usize {
    select!(core::mem::size_of::<Option<core::num::NonZero<u32>>>()) ^ x
}

macro_rules! arity {
    ($a:expr, $b:expr) => {
        2u32
    };
    ($a:expr) => {
        1u32
    };
    ($($other:tt)*) => {
        3u32
    };
}

#[unsafe(no_mangle)]
pub fn count(x: u32) -> u32 {
    x ^ (arity!(|a, b| a + b) | arity!(foo::<A, B>(1, 2), |x, y| x ^ y) << 2 | arity!(x + 1) << 4)
}

#[unsafe(no_mangle)]
pub fn cast_chain(x: u32, y: u32) -> u32 {
    select!(x as u8 as u32, y.rotate_left(7) as u16 as u32)
}

#[unsafe(no_mangle)]
pub fn cast_closure(x: u32) -> u32 {
    invoke!(|v: u32| (v as u16).rotate_right(1) as u32, x)
}

#[unsafe(no_mangle)]
pub fn cast_method(p: *const u32, y: usize) -> usize {
    select!(p.cast::<u8>() as usize, y.wrapping_add(11))
}

#[unsafe(no_mangle)]
pub fn cast_boundary(x: u32) -> u32 {
    x ^ (arity!(p as *const Pair<A, B>)
        | arity!(y as <T as Trait<A, B>>::Item, v) << 2
        | arity!(p.cast::<Pair<A, B>>(), q as fn(u8, u16) -> u32) << 4
        | arity!([1u32, 2][0] as u16 + 1) << 6)
}
