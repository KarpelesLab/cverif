#![no_std]

enum Value {
    Word(u32),
    Pair(u32, u32),
    Point { x: u32, y: u32 },
    Empty,
}

use Value::{Point, Word as Single};
type Data = Value;

#[unsafe(no_mangle)]
pub fn named_variant(x: u32, y: u32) -> u32 {
    let v = if x < 4 { Point { y, x } } else { Value::Empty };
    match v {
        Point { x: a, y } if a != 0 => y / a,
        Point { x, .. } => x ^ y,
        _ => 42,
    }
}

#[unsafe(no_mangle)]
pub fn tuple_variant(x: u32, y: u32) -> u32 {
    let value: Data = if x == 0 { Single(y) } else { Data::Pair(y, x) };
    match value {
        Value::Empty => 5,
        Value::Point { .. } => 6,
        Single(a) => a ^ 7,
        Value::Pair(b, a) => a.wrapping_sub(b),
    }
}

#[unsafe(no_mangle)]
pub fn if_variant(x: u32, y: u32) -> u32 {
    let value = if y == 0 { Single(x) } else { Data::Pair(x, y) };
    if let Value::Pair(a, b) = value {
        a / b
    } else {
        x
    }
}

#[unsafe(no_mangle)]
pub fn variant_else(x: u32, y: u32) -> u32 {
    let v = if y == x { Value::Empty } else { Point { x, y } };
    let Point { x: a, y: mut b } = v else { return y; };
    b ^= 42;
    b.wrapping_sub(a)
}

#[unsafe(no_mangle)]
pub fn variant_loop(x: u32) -> u32 {
    let mut v = Single(x);
    let mut sum = 0u32;
    while let Single(n) = v {
        sum = sum.wrapping_add(n);
        v = Value::Empty;
    }
    sum ^ 9
}

enum Sign { Negative, Zero, Positive }

#[unsafe(no_mangle)]
pub fn local_unit_variants(x: i32) -> i32 {
    let state = if x < 0 { Sign::Negative } else if x == 0 { Sign::Zero } else { Sign::Positive };
    match state {
        Sign::Negative => -1,
        Sign::Zero => 0,
        Sign::Positive => 1
    }
}

mod choices {
    pub enum Choice {
        #[cfg(target_pointer_width = "32")]
        Some { key: u32, value: u32 },
        #[cfg(not(target_pointer_width = "32"))]
        Some(u64, u64),
        #[cfg_attr(target_arch = "arm", allow(dead_code))]
        Failed(u32),
        None,
    }

    #[repr(u8)]
    pub enum Status {
        Good = 1 << 2,
        #[cfg_attr(target_arch = "arm", cfg(any()))]
        Desktop = 12,
        Retry,
        Broken = 13,
    }

    pub use Choice::*;
}

mod consumer {
    use crate::choices::{Status as Code, *};
    use Code::*;

    #[unsafe(no_mangle)]
    pub fn local_constructors(x: u32, y: u32) -> u32 {
        let item = if x == 0 { None } else if y == 0 { Failed(x) } else { Some { key: x, value: y } };
        match item {
            None => 17,
            Failed(value) => value ^ 23,
            Some { key, value } => key.wrapping_add(value),
        }
    }

    #[unsafe(no_mangle)]
    pub fn local_discriminants(x: u32) -> u32 {
        let code = if x == 0 { Broken } else if x == 1 { Retry } else { Good };
        match code {
            Broken => 15,
            Retry => Retry as u32,
            Good => Good as u32,
        }
    }
}
