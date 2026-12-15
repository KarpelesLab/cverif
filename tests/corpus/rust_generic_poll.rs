#![no_std]
use core::task::Poll as State;

#[inline(never)]
fn either<T>(x: T, y: T, which: bool) -> T {
    if which { x } else { y }
}

#[unsafe(no_mangle)]
pub fn by_value(x: State<u32>, y: State<u32>, which: bool) -> State<u32> {
    either(x, y, which)
}

#[unsafe(no_mangle)]
pub fn explicit(x: State<u16>, y: State<u16>, which: bool) -> State<u16> {
    either::<State<u16>>(x, y, !which)
}

#[inline(never)]
fn fallback<T>(p: core::task::Poll<T>, other: T) -> T {
    match p {
        State::Ready(v) => v,
        State::Pending => other,
    }
}

#[unsafe(no_mangle)]
pub fn inside(p: State<usize>, n: usize) -> usize {
    fallback(p, n ^ 21)
}
