#![no_std]

use core::task::Poll;

#[unsafe(no_mangle)]
pub fn boolean_option(b: bool, live: bool) -> Option<bool> {
    live.then_some(b)
}

#[unsafe(no_mangle)]
pub fn fallback(x: Option<bool>) -> bool {
    x.unwrap_or(true)
}

#[unsafe(no_mangle)]
pub fn flip(x: Option<bool>) -> Option<bool> {
    x.map(|b| !b)
}

#[unsafe(no_mangle)]
pub fn option_byte(x: Option<bool>) -> u8 {
    match x {
        Some(true) => 7,
        Some(false) => 9,
        None => 11,
    }
}

#[unsafe(no_mangle)]
pub fn failed(b: bool, ok: bool) -> Result<(), bool> {
    if ok { Ok(()) } else { Err(b) }
}

#[unsafe(no_mangle)]
pub fn success(b: bool, ok: bool) -> Result<bool, ()> {
    if ok { Ok(b) } else { Err(()) }
}

#[unsafe(no_mangle)]
pub fn error_byte(x: Result<(), bool>) -> u32 {
    match x {
        Ok(()) => 123,
        Err(b) => u32::from(!b),
    }
}

#[unsafe(no_mangle)]
pub fn propagate(x: Result<bool, ()>) -> Result<u32, ()> {
    Ok(u32::from(x?) ^ 23)
}

#[unsafe(no_mangle)]
pub fn poll(x: Poll<bool>) -> Poll<bool> {
    x.map(|n| !n)
}

#[unsafe(no_mangle)]
pub fn wait(ready: bool, x: bool) -> Poll<bool> {
    if ready { Poll::Ready(!x) } else { Poll::Pending }
}

#[unsafe(no_mangle)]
pub fn render(x: Poll<bool>) -> u8 {
    match x {
        Poll::Pending => 4,
        Poll::Ready(value) => u8::from(value),
    }
}
