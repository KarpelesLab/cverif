#![no_std]

#[repr(C)]
pub enum Choice {
    Empty,
    Flag(bool),
    Raw(u8),
}

#[repr(u8)]
pub enum Tiny {
    Gone,
    Selected(Choice),
    Bytes([u8; 2]),
}

#[unsafe(no_mangle)]
pub fn select(v: Tiny) -> u8 {
    match v {
        Tiny::Gone => 5,
        Tiny::Selected(inner) => match inner {
            Choice::Empty => 6,
            Choice::Flag(b) => b as u8,
            Choice::Raw(n) => n,
        },
        Tiny::Bytes(bytes) => bytes[1],
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn build(n: u8) -> Tiny {
    if n == 0 {
        Tiny::Gone
    } else if n == 1 {
        Tiny::Selected(Choice::Empty)
    } else {
        Tiny::Selected(Choice::Raw(n))
    }
}

#[unsafe(no_mangle)]
pub fn write_nested(dst: &mut Tiny, n: u8) {
    *dst = Tiny::Selected(Choice::Raw(n ^ 12));
}

#[repr(C, u16)]
pub enum Wide {
    Empty = 0x1234,
    Data(u32),
    Small(u8),
}

#[repr(u8)]
pub enum Outer {
    Value(Wide),
    Other(u8),
    Empty,
}

#[unsafe(no_mangle)]
pub fn adjust_nested(v: Outer) -> Outer {
    match v {
        Outer::Value(inner) => match inner {
            Wide::Empty => Outer::Empty,
            Wide::Data(n) => Outer::Value(Wide::Data(n ^ 42)),
            Wide::Small(n) => Outer::Value(Wide::Small(n ^ 13)),
        },
        Outer::Other(x) => Outer::Other(x),
        Outer::Empty => Outer::Value(Wide::Empty),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn receive_nested(v: Outer, salt: u32) -> u32 {
    match v {
        Outer::Value(inner) => match inner {
            Wide::Empty => 0,
            Wide::Data(n) => n ^ salt,
            Wide::Small(n) => n as u32,
        },
        Outer::Other(x) => x as u32,
        Outer::Empty => 17,
    }
}

#[unsafe(no_mangle)]
pub fn change_nested(v: &mut Outer, x: u32) {
    if let Outer::Value(inner) = v {
        if let Wide::Data(n) = inner {
            *n ^= x;
        }
    }
}

#[repr(C)]
pub enum Shared {
    Code(u8),
    Wide(Wide),
}

#[unsafe(no_mangle)]
pub fn shared_code(v: &Shared) -> u8 {
    match v {
        Shared::Code(n) => *n,
        Shared::Wide(_) => 19,
    }
}

#[repr(u32)]
pub enum Third {
    Item { value: Outer, note: u8 },
    Empty,
}

#[unsafe(no_mangle)]
pub fn three_levels(v: &Third) -> u32 {
    match v {
        Third::Item { value, note } => match value {
            Outer::Value(inner) => match inner {
                Wide::Data(n) => *n ^ (*note as u32),
                _ => 2,
            },
            _ => 3,
        },
        Third::Empty => 4,
    }
}

#[repr(u64)]
pub enum Two {
    Values(Tiny, Tiny) = 0x1_0000_0000,
    Empty,
}

#[unsafe(no_mangle)]
pub fn two_arguments(a: u8, b: u8) -> Two {
    Two::Values(Tiny::Selected(Choice::Raw(a)), Tiny::Bytes([b, 29]))
}

#[unsafe(no_mangle)]
pub fn select_direct(v: Tiny) -> u8 {
    match v {
        Tiny::Selected(Choice::Flag(b)) if b => 11,
        Tiny::Gone => 12,
        Tiny::Selected(Choice::Raw(n)) => n ^ 31,
        Tiny::Selected(Choice::Empty) => 13,
        Tiny::Bytes(bytes) => bytes[0],
        Tiny::Selected(Choice::Flag(_)) => 14,
    }
}

#[unsafe(no_mangle)]
pub fn direct_update(v: &mut Outer, x: u8) -> u8 {
    if let Outer::Value(Wide::Small(n)) = v {
        *n ^= x;
        *n
    } else {
        42
    }
}

#[unsafe(no_mangle)]
pub fn explicit_update(v: &mut Outer) {
    match *v {
        Outer::Value(Wide::Data(ref mut word)) => { *word ^= 17; }
        _ => {}
    }
}

#[unsafe(no_mangle)]
pub fn named_direct(v: &Third) -> u32 {
    match v {
        Third::Item { note, value: Outer::Value(Wide::Data(n)) } => *n ^ *note as u32,
        Third::Item { value: Outer::Other(code), .. } => *code as u32,
        _ => 33,
    }
}

#[repr(u8)]
pub enum Bit {
    Off,
    Number(u8),
}

#[repr(u8)]
pub enum Duo {
    Values { a: Bit, b: Bit },
    Empty,
}

#[unsafe(no_mangle)]
pub fn siblings(v: &Duo) -> u8 {
    match v {
        Duo::Values { b: Bit::Number(y), a: Bit::Number(x) } => *x ^ *y,
        Duo::Values { a: Bit::Number(n), .. } => *n ^ 12,
        Duo::Values { b: Bit::Number(n), .. } => *n ^ 3,
        Duo::Values { a: Bit::Off, b: Bit::Off } => 2,
        Duo::Empty => 1,
    }
}
