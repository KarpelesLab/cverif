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
