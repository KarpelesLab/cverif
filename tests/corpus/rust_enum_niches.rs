#![no_std]

use core::cmp::Ordering;
use core::task::Poll;

#[repr(u8)]
pub enum Code {
    Start = 1,
    Stop = 7,
    Invalid = 15,
}

#[unsafe(no_mangle)]
pub fn empty() -> Option<Ordering> {
    None
}

#[unsafe(no_mangle)]
pub fn presence(x: Option<Ordering>) -> bool {
    x.is_some()
}

#[unsafe(no_mangle)]
pub fn score(x: Option<Ordering>) -> i8 {
    x.unwrap_or(Ordering::Greater) as i8
}

#[unsafe(no_mangle)]
pub fn promote(x: Ordering) -> Option<Ordering> {
    Some(x)
}

#[unsafe(no_mangle)]
pub fn code(x: Option<Code>) -> u8 {
    x.unwrap_or(Code::Invalid) as u8
}

#[unsafe(no_mangle)]
pub fn ready(x: Poll<Code>) -> u8 {
    match x {
        Poll::Pending => 82,
        Poll::Ready(c) => c as u8,
    }
}

#[unsafe(no_mangle)]
pub fn reply(x: Result<Code, ()>) -> u8 {
    x.unwrap_or(Code::Stop) as u8
}

#[unsafe(no_mangle)]
pub fn failed(x: Result<(), Code>) -> u8 {
    x.err().unwrap_or(Code::Start) as u8
}

#[unsafe(no_mangle)]
pub fn make(b: bool) -> Option<Code> {
    if b { Some(Code::Stop) } else { None }
}

#[unsafe(no_mangle)]
pub fn make_reply(b: bool) -> Result<(), Code> {
    if b { Err(Code::Invalid) } else { Ok(()) }
}

#[unsafe(no_mangle)]
pub fn make_poll(b: bool) -> Poll<Code> {
    if b { Poll::Ready(Code::Start) } else { Poll::Pending }
}

#[unsafe(no_mangle)]
pub fn ordering_pattern(x: Option<Ordering>) -> u32 {
    match x {
        Some(Ordering::Less | Ordering::Greater) => 11,
        Some(Ordering::Equal) => 12,
        None => 13,
    }
}

#[unsafe(no_mangle)]
pub fn reply_pattern(x: Result<Code, ()>) -> u32 {
    match x {
        Ok(Code::Start | Code::Stop) => 21,
        Ok(Code::Invalid) => 22,
        Err(()) => 23,
    }
}

#[unsafe(no_mangle)]
pub fn failed_pattern(x: Result<(), Code>) -> u32 {
    match x {
        Ok(()) | Err(Code::Invalid) => 31,
        Err(Code::Start) => 32,
        Err(Code::Stop) => 33,
    }
}

#[unsafe(no_mangle)]
pub fn poll_pattern(x: Poll<Code>) -> u32 {
    match x {
        Poll::Ready(Code::Invalid) => 41,
        Poll::Ready(Code::Start | Code::Stop) => 42,
        Poll::Pending => 43,
    }
}
