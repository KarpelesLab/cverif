#![no_std]

#[repr(u8)]
pub enum Tiny {
    Empty,
    Bytes([u8; 2]),
}

#[unsafe(no_mangle)]
pub fn flip(v: Tiny) -> Tiny {
    match v {
        Tiny::Empty => Tiny::Bytes([7, 9]),
        Tiny::Bytes(bytes) => Tiny::Bytes([bytes[1], bytes[0]]),
    }
}

#[repr(C, u8)]
pub enum Bytes {
    Small([u8; 5]) = 3,
    Pair { data: [u16; 2], extra: u8 } = 12,
    Empty,
}

#[unsafe(no_mangle)]
pub fn sample(v: Bytes) -> u16 {
    match v {
        Bytes::Small(bytes) => bytes[4] as u16,
        Bytes::Pair { data, extra } => data[0] ^ data[1] ^ extra as u16,
        Bytes::Empty => 11,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn packet(x: u16, y: u8) -> Bytes {
    if y == 0 {
        Bytes::Small([y; 5])
    } else {
        Bytes::Pair { data: [x, 42], extra: y }
    }
}

#[unsafe(no_mangle)]
pub fn change(v: &mut Bytes, x: u16) {
    if let Bytes::Pair { data, .. } = v {
        data[1] ^= x;
    }
}

#[repr(C)]
pub struct Header {
    pub kind: u8,
    pub count: u16,
}

#[repr(C)]
pub struct Record(pub Header, pub [u8; 3]);

#[repr(u8)]
pub enum Packet {
    Header(Record),
    Code(u8),
    Empty,
}

#[unsafe(no_mangle)]
pub fn decode(v: &Packet) -> u16 {
    match v {
        Packet::Header(record) => record.0.count ^ record.1[1] as u16,
        Packet::Code(code) => *code as u16,
        Packet::Empty => 0,
    }
}

#[unsafe(no_mangle)]
pub fn adjust(v: Packet, x: u8) -> Packet {
    match v {
        Packet::Header(mut r) => {
            r.0.kind ^= x;
            Packet::Header(r)
        }
        Packet::Code(code) => Packet::Code(code ^ 3),
        Packet::Empty => Packet::Empty,
    }
}

#[unsafe(no_mangle)]
pub fn write_header(v: &mut Packet, x: u16, b: u8) {
    *v = Packet::Header(Record(Header { kind: b, count: x }, [3, b, 17]));
}

#[repr(C)]
pub struct Single(pub u32);

#[repr(u8)]
pub enum SingleValue {
    Empty,
    Value(Single),
}

#[unsafe(no_mangle)]
pub fn get_single(v: SingleValue) -> u32 {
    match v {
        SingleValue::Value(s) => s.0,
        SingleValue::Empty => 0,
    }
}

#[repr(transparent)]
pub struct Word(pub u32);

#[repr(u8)]
pub enum WordValue {
    Empty,
    Value(Word),
}

#[unsafe(no_mangle)]
pub fn get_word(v: WordValue) -> u32 {
    match v {
        WordValue::Value(w) => w.0,
        WordValue::Empty => 1,
    }
}

#[repr(u8)]
pub enum ArrayValue {
    Empty,
    Value([u32; 1]),
}

#[unsafe(no_mangle)]
pub fn get_array(v: ArrayValue) -> u32 {
    match v {
        ArrayValue::Value(a) => a[0],
        ArrayValue::Empty => 2,
    }
}

enum Local {
    No,
    Yes([u8; 2]),
}

#[unsafe(no_mangle)]
pub fn local_array(x: u8, y: u8) -> u8 {
    let v = if x == 0 { Local::No } else { Local::Yes([x, y]) };
    match v {
        Local::No => 7,
        Local::Yes(a) => a[1],
    }
}

#[repr(u32)]
pub enum Code {
    A = 0x100,
    B = 0x03000000,
}

#[repr(C, packed)]
pub struct Packed(pub Code);

#[repr(u8)]
pub enum Unaligned {
    Code(Packed),
    Raw([u8; 4]),
}

#[unsafe(no_mangle)]
pub fn packed(v: Unaligned) -> u32 {
    match v {
        Unaligned::Code(p) => p.0 as u32,
        Unaligned::Raw(b) => u32::from_le_bytes(b),
    }
}

#[repr(C, align(8))]
pub struct Aligned(pub u32);

#[repr(C, u8)]
pub enum AlignedValue {
    Empty,
    Value(Aligned),
}

#[unsafe(no_mangle)]
pub extern "C" fn aligned(x: u32, v: AlignedValue) -> u32 {
    match v {
        AlignedValue::Empty => x,
        AlignedValue::Value(a) => x ^ a.0,
    }
}
