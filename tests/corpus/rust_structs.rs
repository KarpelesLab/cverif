#![no_std]
use crate::packet::Header as H;
type Word = u32;

#[unsafe(no_mangle)]
pub fn payload(p: &H) -> Word {
    p.total.wrapping_sub(p.offset as Word)
}

mod packet {
    #[derive(Clone, Copy)]
    #[repr(C)]
    pub struct Header {
        pub kind: u8,
        pub offset: u16,
        pub total: crate::Word,
    }
}

#[unsafe(no_mangle)]
pub fn update(p: &mut H, x: Word) -> Word {
    p.total ^= x;
    p.total
}

#[unsafe(no_mangle)]
pub extern "C" fn consume(h: H) -> Word {
    h.total ^ (h.kind as u32)
}

#[unsafe(no_mangle)]
pub extern "C" fn make(x: u32) -> H {
    H { total: x, kind: 3, offset: 2 }
}

#[unsafe(no_mangle)]
pub fn local_pair(a: Word, b: u32) -> Word {
    let mut p = Pair { b, a };
    p.a ^= p.b;
    p.a
}
struct Pair { a: Word, b: Word }

#[unsafe(no_mangle)]
pub fn tuple(x: u32) -> u32 {
    let y = Wrap(x);
    y.0.wrapping_add(5)
}

#[repr(transparent)]
struct Wrap(u32);

#[unsafe(no_mangle)]
pub fn destructure(x: u32, y: u32) -> u32 {
    let (mut y, x, _) = (x, y, 3u8);
    y = y.rotate_right(5);
    y ^ x
}

#[unsafe(no_mangle)]
pub extern "C" fn select_tuple(x: u16, y: u32) -> u32 {
    let mut pair = (x, y);
    pair.0 ^= 7;
    (pair.0 as u32).wrapping_add(pair.1)
}

const MASK: u32 = (1 << settings::BITS) - 1;
mod settings {
    pub const BITS: usize = N * 2;
    pub const N: usize = 2;
}
use settings::N as COUNT;
const SIGNED: i8 = -3;

#[unsafe(no_mangle)]
pub fn constant_bits(x: u32) -> u32 {
    (x & MASK) ^ (SIGNED as u32) ^ (b'\x31' as u32)
}

#[unsafe(no_mangle)]
pub fn fixed_length(pair: &[u32; COUNT]) -> u32 {
    pair[COUNT - 1]
}

const SPECIAL: u8 = 10;
#[unsafe(no_mangle)]
pub extern "C" fn digit(c: u8) -> u32 {
    let n: u32 = match c {
        b'0'..=b'9' => (c - b'0') as u32,
        SPECIAL | b'\r' => 10,
        n if n == b'+' => 11,
        _ => 12,
    };
    n ^ 5
}
#[unsafe(no_mangle)]
pub extern "C" fn signed_range(x: i32) -> i32 {
    match x {
        ..-1 => 2,
        n @ -1..=1 => n,
        _ => 3,
    }
}
#[unsafe(no_mangle)]
pub fn flag(x: u32) -> u32 {
    match x > 100 {
        true => 100,
        false => x,
    }
}

#[repr(u8)]
pub enum Mode { Idle, Ready = 3, Busy }
use Mode::{Ready, Busy};

#[unsafe(no_mangle)]
pub extern "C" fn mode_code(x: Mode) -> u32 {
    match x {
        Mode::Idle => 4,
        Ready => 2,
        Busy => 9,
    }
}

#[repr(i16)]
pub enum Flag { Error = -2, Unset, Valid = 1 }

#[unsafe(no_mangle)]
pub extern "C" fn flag_number(x: Flag) -> i32 {
    x as i32
}

impl H {
    #[inline(always)]
    pub fn get(&self) -> Word { self.total ^ self.offset as Word }
    #[inline(always)]
    pub fn set(&mut self, value: Word) {
        self.total = Self::trim(value);
    }
    #[inline(never)]
    pub fn trim(x: Word) -> Word { x & 0x7fff }

    #[unsafe(no_mangle)]
    pub extern "C" fn new_header(total: Word) -> Self {
        Self { total, kind: 1, offset: 5 }
    }
}

#[unsafe(no_mangle)]
pub fn use_method(h: &mut H, value: Word) -> Word {
    h.set(value);
    h.get()
}

#[unsafe(no_mangle)]
pub fn local_method(value: Word) -> Word {
    let mut h = H { total: 1, kind: 2, offset: 16 };
    h.set(value);
    H::get(&h)
}

mod traits {
    pub trait Read {
        fn delta(&self) -> u32;
        #[inline(never)]
        fn total(&self, extra: u32) -> u32 {
            self.delta().wrapping_add(extra)
        }
    }
}

use crate::traits::Read as Value;
impl Value for H {
    #[inline(never)]
    fn delta(&self) -> u32 {
        self.total ^ 9
    }
}

#[unsafe(no_mangle)]
pub fn read_trait(h: &H, x: Word) -> Word {
    h.total(x)
}

#[unsafe(no_mangle)]
pub fn qualified_trait(h: &H) -> Word {
    <H as Value>::delta(h).rotate_left(2)
}
