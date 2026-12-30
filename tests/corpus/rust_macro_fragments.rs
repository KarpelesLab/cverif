#![no_std]

macro_rules! apply {
    ($f:expr $(, $x:expr)*) => { $f($($x),*) };
}
macro_rules! forward {
    ($f:expr, $x:expr, $y:expr) => {
        apply!(($f), $x, $y)
    };
}
macro_rules! bind {
    ($f:expr, $a:expr) => {{
        let action = $f;
        action($a)
    }};
}
macro_rules! map {
    ($f:expr, $x:expr) => {
        $x.map($f).unwrap_or(7)
    };
}

#[unsafe(no_mangle)]
pub fn pair(a: u32, b: u32) -> u32 {
    forward!(|x: u32, y: u32| -> u32 { x.rotate_left(3) ^ y }, a, b)
}

#[unsafe(no_mangle)]
pub fn bound(action: u32) -> u32 {
    bind!(|x: u32| action.wrapping_sub(x), 5)
}

#[unsafe(no_mangle)]
pub fn mapped(x: u32, y: u32) -> u32 {
    map!(move |v: u32| v ^ y, x.checked_add(1))
}

#[unsafe(no_mangle)]
pub fn snapshot(mut x: u32, y: u32) -> u32 {
    let value = apply!(move |z: u32| x.wrapping_add(z), {
        x = y;
        x
    });
    value.rotate_right(5)
}

#[unsafe(no_mangle)]
pub fn repeated(mut x: u32) -> u32 {
    let mut step = move || {
        x = x.wrapping_add(9);
        x
    };
    apply!(step);
    apply!(step)
}

macro_rules! kind {
    ($t:ty) => { 1u32 };
    ($t:ty = $n:expr) => { $n };
    ($t:ty > $n:expr) => { $n + 1u32 };
    ($($other:tt)*) => { 3u32 };
}
macro_rules! path {
    ($p:path = $n:literal) => { $n };
    ($p:path > $n:literal) => { $n + 1u32 };
    ($($other:tt)*) => { 3u32 };
}
macro_rules! by_path {
    ($p:path) => { kind!($p + Send) };
}
macro_rules! by_type {
    ($t:ty) => { kind!($t + Send) };
}

#[unsafe(no_mangle)]
pub fn bounds(x: u32) -> u32 {
    x ^ (kind!(A + B)
        | kind!(for<'a> Fn(&'a u8) + 'static) << 2
        | kind!('a + Sync) << 4
        | kind!(?Sized + Send) << 6
        | kind!((A) + B) << 8
        | kind!(dyn A +) << 10
        | by_path!(Vec<u8>) << 12
        | by_type!(Vec<u8>) << 14)
}

#[unsafe(no_mangle)]
pub fn joint_type(x: u32) -> u32 {
    x ^ (kind!(Vec<u8>=5u32)
        | kind!(Vec<Vec<u8>>=6u32) << 3
        | kind!(&Vec<u8>=7u32) << 6
        | kind!(Vec<u8>> 4u32) << 9
        | kind!(Vec<u8>>=8u32) << 12
        | kind!(A + Fn() -> Vec<u8>=2u32) << 15)
}

#[unsafe(no_mangle)]
pub fn joint_path(x: u32) -> u32 {
    x ^ (path!(Vec<u8>=4u32)
        | path!(Vec<Vec<u8>>=6u32) << 3
        | path!(Vec<u8>> 1u32) << 6
        | path!(Vec<u8>>=8u32) << 9
        | path!(A + B) << 12)
}

macro_rules! distinct {
    ($t:ty > = $n:literal) => { 1u32 };
    (Vec < u8 >>= $n:literal) => { $n };
    ($($other:tt)*) => { 3u32 };
}
macro_rules! pairs {
    ($($t:ty = $n:literal),+) => { 0u32 $(+ $n)+ };
}
macro_rules! chain {
    ($($t:ty)=+) => { 0u32 $(+ kind!($t))+ };
}

#[unsafe(no_mangle)]
pub fn joint_repetition(x: u32) -> u32 {
    x ^ (pairs!(Vec<u8>=10u32, Vec<Vec<u8>>=11u32)
        | chain!(Vec<u8>=Vec<Vec<u8>>=u8) << 5
        | distinct!(Vec<u8>>=4u32) << 9)
}
