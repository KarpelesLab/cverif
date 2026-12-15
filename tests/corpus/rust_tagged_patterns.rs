#![no_std]

use core::cmp::Ordering::{self, Equal, Greater, Less};
use core::task::Poll::{self, Pending, Ready};

#[unsafe(no_mangle)]
pub fn classify(x: i32, y: i32) -> u32 {
    match x.partial_cmp(&y) {
        Some(Ordering::Less) => 1,
        Some(Ordering::Greater) => 2,
        Some(Ordering::Equal) => 3,
        None => 4,
    }
}

#[unsafe(no_mangle)]
pub fn present(x: u8, y: u8, live: bool) -> u32 {
    let cmp = if live { x.partial_cmp(&y) } else { None };
    match cmp {
        Some(Less | Greater) => 11,
        Some(Equal) | None => 13,
    }
}

#[unsafe(no_mangle)]
pub fn bounded(x: Option<u8>) -> u32 {
    const FIRST: u8 = 19;
    match x {
        Some(..FIRST) => 3,
        Some(FIRST | 20) => 4,
        Some(v @ 21..=64) if v != 32 => v as u32,
        Some(21..=64) => 5,
        Some(65..) => 6,
        None => 0,
    }
}

#[unsafe(no_mangle)]
pub fn mixed(x: Result<i8, u16>) -> u32 {
    match x {
        Ok(..=-1) => 15,
        Ok(0..) | Err(0 | 9) => 17,
        Err(n) => n as u32,
    }
}

#[unsafe(no_mangle)]
pub fn err_bytes(x: Result<bool, u8>) -> u32 {
    match x {
        Ok(true | false) => 21,
        Err(0..=254) => 22,
        Err(255) => 23,
    }
}

#[unsafe(no_mangle)]
pub fn poll(x: Poll<i16>) -> u32 {
    match x {
        Ready(-7..=-1 | 2) => 33,
        Ready(3..) => 34,
        Pending => 35,
        Ready(_) => 36,
    }
}

#[unsafe(no_mangle)]
pub fn nested(x: u32) -> u32 {
    let p: Poll<Option<Result<u32, u32>>> =
        if x == 0 { Pending } else if x == 1 { Ready(None) }
        else if x < 5 { Ready(Some(Ok(x))) } else { Ready(Some(Err(x))) };
    match p {
        Ready(Some(Ok(..=3))) => 41,
        Ready(Some(Ok(4..))) | Ready(Some(Err(5))) => 42,
        Ready(Some(Err(0..5 | 6..))) => 43,
        Ready(None) => 44,
        Pending => 45,
    }
}

#[unsafe(no_mangle)]
pub fn branch(x: u32, y: u32) -> u32 {
    if let Some(Less | Equal) = x.partial_cmp(&y) { 51 } else { 52 }
}

#[unsafe(no_mangle)]
pub fn retry(x: Option<u32>) -> u32 {
    let Some(v @ 7..=13) = x else { return 61; };
    v ^ 62
}

#[unsafe(no_mangle)]
pub fn step(x: u8) -> u8 {
    let mut n = x & 7;
    while let Some(v @ 2..=7) = n.checked_sub(1) {
        n = v;
    }
    n
}

#[unsafe(no_mangle)]
pub fn borrowed(x: Option<&u8>) -> u32 {
    match x {
        Some(&0) => 71,
        Some(&n) => n as u32,
        None => 72,
    }
}

#[repr(i8)]
pub enum Level { Low = -4, Middle, High = 25 }

#[unsafe(no_mangle)]
pub fn level(live: bool, level: Level) -> u32 {
    let v = if live { Some(level) } else { None };
    match v {
        Some(Level::Low | Level::High) => 81,
        Some(Level::Middle) => 82,
        None => 83,
    }
}

#[unsafe(no_mangle)]
pub fn once(x: &mut u32) -> u32 {
    match { *x ^= 7; x.checked_add(1) } {
        Some(1 | 13) => 91,
        Some(v) => v,
        None => 93,
    }
}

#[unsafe(no_mangle)]
pub fn repeated_guard(input: Option<u8>) -> u32 {
    let mut count = 0u32;
    match input {
        Some(0..=3 | 1..=5) if { count += 1; false } => 101,
        Some(1) | Some(1) if { count += 2; count == 6 } => 102,
        _ => count,
    }
}
