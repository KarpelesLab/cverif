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
