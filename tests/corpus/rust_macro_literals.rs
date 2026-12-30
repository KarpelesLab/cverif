#![no_std]

// Forward a bracketed token tree, then each literal, through the same
// competing arms. The literal is one opaque argument on the final call.
macro_rules! define {
    ($name:ident, $n:literal) => {
        #[unsafe(no_mangle)]
        pub fn $name(x: u32) -> u32 {
            x ^ $n
        }
    };
    ($name:ident, [$($n:literal),+]) => {
        $(define!($name, $n);)+
    };
    ($(($name:ident, $group:tt),)+) => {
        $(define!($name, $group);)+
    };
}
define! {
    (left, [11u32]),
    (right, [23u32]),
}

macro_rules! select {
    (1) => { 1u32 };
    (true) => { 2u32 };
    (-1) => { 3u32 };
    ($i:ident) => { 4u32 };
    ($l:literal) => { 5u32 };
    ($e:expr) => { 6u32 };
    ($($other:tt)*) => { 7u32 };
}
macro_rules! relay {
    ($value:tt) => { select!($value) };
}
macro_rules! send {
    (lit $v:literal) => { relay!($v) };
    (value $v:expr) => { relay!($v) };
    (negate $v:expr) => { send!(value -$v) };
    (sum $v:literal) => { send!(value $v + 2) };
}

#[unsafe(no_mangle)]
pub fn captures(x: u32) -> u32 {
    x ^ (select!(1)
        | send!(lit 1) << 3
        | send!(lit true) << 6
        | send!(lit -1) << 9
        | send!(lit "value") << 12
        | send!(value 1) << 15
        | send!(value -1) << 18
        | send!(value 'a') << 21
        | send!(value #[allow(unused)] 1) << 24)
}

#[unsafe(no_mangle)]
pub fn expressions(x: u32) -> u32 {
    x ^ (send!(value (1))
        | send!(value 1 + 2) << 3
        | send!(value { 1 }) << 6
        | send!(negate 3) << 9
        | send!(negate -4) << 12
        | send!(sum 5) << 15)
}

macro_rules! plus {
    ($n:literal) => { $n.wrapping_add(7) };
    ($e:expr) => { 99i32 };
}
macro_rules! negative {
    ($n:expr) => { plus!(-$n) };
}

#[unsafe(no_mangle)]
pub fn sign(x: i32) -> i32 {
    x ^ (plus!(-3i32) | negative!(4i32) << 4)
}
