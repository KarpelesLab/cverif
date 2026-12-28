#![no_std]

// rustc tries the arms in order. A type is taken where it stands in the
// first arm, and the arm does not match when something is left over.
macro_rules! adder {
    ($name:ident: $t:ty) => {
        adder!($name: $t, 1);
    };
    ($name:ident: $t:ty, $($step:literal)?) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn $name(x: $t) -> $t {
            x.wrapping_add(0 $(+ $step)?)
        }
    };
}

adder!(by_one: u32);
adder!(by_six: u32, 6);
adder!(by_none: u32,);

// Which arm it is shows in the value.
macro_rules! kind {
    ($t:ty) => {
        1u32
    };
    ($t:ty, $($rest:tt)*) => {
        2u32
    };
    ($t:ty = $($rest:tt)*) => {
        3u32
    };
    ($($rest:tt)*) => {
        4u32
    };
}

#[unsafe(no_mangle)]
pub extern "C" fn types(x: u32) -> u32 {
    x ^ (kind!(Option<u32>)
        | kind!(Option<(u8, u16)>, x) << 3
        | kind!([u8; 4] = x) << 6
        | kind!(u32 x) << 9
        | kind!(5) << 12
        | kind!(&u32, 5) << 15
        | kind!(!x) << 18
        | kind!(-1) << 21
        | kind!(u32 as u64) << 24
        | kind!(struct) << 27)
}

// A path is no qualified path, and a macro's name is a path before `!`.
macro_rules! named {
    ($p:path) => {
        1u32
    };
    ($p:path, $($rest:tt)*) => {
        2u32
    };
    ($($rest:tt)*) => {
        3u32
    };
}

#[unsafe(no_mangle)]
pub extern "C" fn paths(x: u32) -> u32 {
    x ^ (named!(core::cmp::max)
        | named!(core::cmp::max, x) << 2
        | named!(<u32 as Default>::default) << 4
        | named!(Option<u32>) << 6
        | named!(kind!(u32)) << 8
        | named!(a + b) << 10
        | named!(5, x) << 12)
}

// What an outer macro captured is one whole fragment for the inner one: a
// type stays a type, a path is a path or a type, and an expression begins
// neither.
macro_rules! pass_type {
    ($t:ty) => {
        kind!($t)
            | kind!($t, 1) << 3
            | kind!($t = 1) << 6
            | kind!($t x) << 9
            | kind!($t + Send) << 12
            | kind!(&$t) << 15
            | kind!($t<u8>) << 18
            | named!($t) << 21
            | named!($t, 1) << 24
    };
}

macro_rules! pass_path {
    ($p:path) => {
        kind!($p)
            | kind!($p, 1) << 3
            | kind!($p<u8>) << 6
            | kind!($p::c) << 9
            | named!($p) << 12
            | named!($p, 1) << 15
            | named!($p::c) << 18
            | named!($p(u8)) << 21
    };
}

macro_rules! pass_other {
    ($e:expr, $l:literal, $b:block, $m:meta) => {
        kind!($e) | kind!($e, 1) << 3 | kind!($l) << 6 | kind!($b) << 9 | kind!($m) << 12
    };
}

#[unsafe(no_mangle)]
pub extern "C" fn forwarded_types(x: u32) -> u32 {
    x ^ (pass_type!(Option<u8>))
}

#[unsafe(no_mangle)]
pub extern "C" fn forwarded_paths(x: u32) -> u32 {
    x ^ (pass_path!(core::option::Option))
}

#[unsafe(no_mangle)]
pub extern "C" fn forwarded_others(x: u32) -> u32 {
    x ^ (pass_other!(x + 1, 5, { 7 }, inline))
}
