#![no_std]

// A visibility is `pub`, a restricted `pub(...)`, or nothing at all.
macro_rules! define {
    ($v:vis fn $name:ident($a:ident) $body:block) => {
        #[unsafe(no_mangle)]
        $v extern "C" fn $name($a: u32) -> u32 $body
    };
}

define!(pub fn public(x) { x.wrapping_add(11) });
define!(pub(crate) fn scoped(x) { x.wrapping_mul(5) });
define!(fn private(x) { x ^ 0x55 });

pub mod inner {
    define!(pub(super) fn upward(x) { x.rotate_left(3) });
    define!(pub(in crate::inner) fn within(x) { !x });
}

// The visibility of the record, of each field and of the method.
macro_rules! record {
    ($sv:vis struct $name:ident { $($fv:vis $field:ident : $ty:ty),* $(,)? }) => {
        #[repr(C)]
        $sv struct $name { $($fv $field: $ty),* }
        impl $name {
            $sv fn sum(&self) -> u32 { 0 $(+ self.$field as u32)* }
        }
    };
}

record!(pub struct Pair { pub a: u16, b: u8, pub(crate) c: u32, });
record!(struct Lone { a: u16 });

#[unsafe(no_mangle)]
pub extern "C" fn total(p: &Pair, q: u16) -> u32 {
    p.sum().wrapping_add(Lone { a: q }.sum())
}

// A written `pub` is the keyword. A visibility that another macro passes
// on, even an empty one, is one opaque fragment: only `vis` and `tt` take it.
macro_rules! pick {
    (pub $n:ident) => { 1u32 };
    ($v:vis $n:ident) => { 2u32 };
    ($($t:tt)*) => { 4u32 };
}
macro_rules! kind {
    ($n:ident $m:ident) => { 1u32 };
    ($t:tt $m:ident) => { 2u32 };
    ($($t:tt)*) => { 4u32 };
}
macro_rules! forward {
    ($v:vis $n:ident) => { pick!($v $n) };
}
macro_rules! through {
    ($v:vis $n:ident) => { kind!($v $n) };
}
// Nothing follows the name: a visibility needs a token to stand before.
macro_rules! tail {
    ($n:ident $v:vis) => { 1u32 };
    ($n:ident) => { 2u32 };
}
// A parenthesis after `pub` is part of it only for a restriction.
macro_rules! shape {
    ($v:vis ($($t:tt)*)) => { 1u32 };
    ($v:vis $n:ident) => { 2u32 };
}

#[unsafe(no_mangle)]
pub extern "C" fn arms(x: u32) -> u32 {
    x.wrapping_mul(pick!(pub a))
        .wrapping_add(forward!(pub a) << 4)
        .wrapping_add(forward!(a) << 8)
        .wrapping_add(kind!(pub a) << 12)
        .wrapping_add(through!(pub(crate) a) << 16)
        .wrapping_add(through!(a) << 20)
        .wrapping_add(tail!(a) << 24)
        .wrapping_add(tail!(a pub) << 28)
}

#[unsafe(no_mangle)]
pub extern "C" fn shapes(x: u32) -> u32 {
    x.wrapping_mul(shape!(pub (u16)))
        .wrapping_add(shape!(pub(crate) u8) << 4)
        .wrapping_add(shape!((u64)) << 8)
        .wrapping_add(shape!(pub (crate::Pair)) << 12)
        .wrapping_add(shape!(pub(self) u8) << 16)
        .wrapping_add(shape!(pub (self::Pair)) << 20)
        .wrapping_add(shape!(pub(in crate::inner) u8) << 24)
        .wrapping_add(shape!(pub (super::Pair, u8)) << 28)
}
