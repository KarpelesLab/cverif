#![no_std]
use core::task::Poll;

#[unsafe(no_mangle)]
pub fn maybe(x: &u32, ok: bool) -> Option<&u32> {
    if ok { Some(x) } else { None }
}

#[unsafe(no_mangle)]
pub fn read(x: Option<&u32>) -> u32 {
    x.copied().unwrap_or(82)
}

#[unsafe(no_mangle)]
pub fn select<'a>(x: Option<&'a u16>, y: &'a u16) -> &'a u16 {
    x.unwrap_or(y)
}

#[unsafe(no_mangle)]
pub fn update(x: Option<&mut u8>, n: u8) {
    if let Some(ptr) = x {
        *ptr ^= n
    }
}

#[unsafe(no_mangle)]
pub fn first(x: &[u16]) -> Option<&u16> {
    x.first()
}

#[unsafe(no_mangle)]
pub fn element(x: &[u32; 4], i: usize) -> Option<&u32> {
    x.get(i)
}

#[unsafe(no_mangle)]
pub fn mapped(x: Option<&u16>) -> Option<u16> {
    Some(*x? ^ 16)
}

#[unsafe(no_mangle)]
pub fn result(x: Result<&u16, ()>) -> u16 {
    match x {
        Ok(n) => *n,
        Err(()) => 19,
    }
}

#[unsafe(no_mangle)]
pub fn swap(x: Result<(), &u8>) -> Result<&u8, ()> {
    match x {
        Ok(()) => Err(()),
        Err(n) => Ok(n),
    }
}

#[unsafe(no_mangle)]
pub fn ready(x: Poll<&u32>) -> u32 {
    match x {
        Poll::Pending => 13,
        Poll::Ready(v) => *v,
    }
}

#[unsafe(no_mangle)]
pub fn wait(x: &u8, ready: bool) -> Poll<&u8> {
    if ready { Poll::Ready(x) } else { Poll::Pending }
}

#[unsafe(no_mangle)]
pub fn slice(x: Poll<&[u8]>) -> Option<&[u8]> {
    match x {
        Poll::Ready(v) => Some(v),
        Poll::Pending => None,
    }
}

#[unsafe(no_mangle)]
pub fn stack(a: u32, b: u32, c: u32, d: u32, x: Option<&u32>) -> u32 {
    a ^ b ^ c ^ d ^ x.copied().unwrap_or(7)
}
