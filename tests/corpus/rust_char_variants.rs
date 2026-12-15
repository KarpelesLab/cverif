#![no_std]
use core::task::Poll;

#[unsafe(no_mangle)]
pub fn to_char(n: u32) -> Option<char> {
    char::from_u32(n)
}

#[unsafe(no_mangle)]
pub fn from_char(x: Option<char>) -> u32 {
    x.unwrap_or('A') as u32
}

#[unsafe(no_mangle)]
pub fn optional(x: char, b: bool) -> Option<char> {
    if b { Some(x) } else { None }
}

#[unsafe(no_mangle)]
pub fn fallible(x: char, b: bool) -> Result<char, ()> {
    if b { Ok(x) } else { Err(()) }
}

#[unsafe(no_mangle)]
pub fn err_char(x: Result<(), char>) -> Option<char> {
    x.err()
}

#[unsafe(no_mangle)]
pub fn char_poll(x: char, b: bool) -> Poll<char> {
    if b { Poll::Ready(x) } else { Poll::Pending }
}

#[unsafe(no_mangle)]
pub fn wait_char(x: Poll<char>) -> u32 {
    match x {
        Poll::Ready(c) => c as u32,
        Poll::Pending => 41,
    }
}

#[unsafe(no_mangle)]
pub fn lift_char(x: Option<char>) -> Option<u32> {
    match x {
        Some(c) => Some(c as u32 ^ 32),
        None => None,
    }
}

#[unsafe(no_mangle)]
pub fn try_result(x: Result<char, ()>) -> Result<u32, ()> {
    Ok(x? as u32 ^ 7)
}

#[unsafe(no_mangle)]
pub fn has(x: Option<char>) -> bool {
    if let Some(c) = x { c != 'z' } else { false }
}
