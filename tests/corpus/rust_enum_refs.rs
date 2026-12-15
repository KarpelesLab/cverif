#![no_std]

#[repr(i8)]
pub enum Event {
    Idle = -6,
    Byte(u8),
    Data { kind: u8, count: u16, value: u32 } = 9,
}

#[unsafe(no_mangle)]
pub fn event_code(event: &Event) -> u32 {
    match event {
        Event::Idle => 1,
        Event::Byte(b) => *b as u32,
        Event::Data { kind, count, value } => (*kind as u32) ^ (*count as u32) ^ *value,
    }
}

#[unsafe(no_mangle)]
pub fn event_guard(event: &Event) -> u32 {
    match *event {
        Event::Data { count, value, .. } if count != 0 => value / count as u32,
        Event::Byte(b) => b as u32,
        _ => 0,
    }
}

#[unsafe(no_mangle)]
pub fn change_byte(event: &mut Event, x: u8) {
    if let Event::Byte(b) = event {
        *b ^= x;
    }
}

#[unsafe(no_mangle)]
pub fn update_event(event: &mut Event, x: u32) -> u32 {
    let Event::Data { count, value, .. } = event else {
        return 123;
    };
    *value = x;
    *count as u32
}

#[repr(C, u8)]
pub enum Packet {
    Number(u8) = 7,
    Header(u32, u16) = 14,
    Empty,
}

#[unsafe(no_mangle)]
pub fn packet_value(packet: &Packet) -> u32 {
    match packet {
        Packet::Number(n) => *n as u32,
        Packet::Header(word, short) => *word ^ (*short as u32),
        Packet::Empty => 0,
    }
}

#[unsafe(no_mangle)]
pub fn layout(event: &Event) -> usize {
    core::mem::size_of_val(event)
        + core::mem::align_of::<Event>() * 16
        + core::mem::size_of::<Packet>() * 256
        + core::mem::align_of::<Packet>() * 4096
}

#[repr(u16)]
pub enum Bits {
    Flag(bool) = 260,
    Number(u8),
}

#[unsafe(no_mangle)]
pub fn borrowed_bits(bits: &Bits) -> u8 {
    match *bits {
        Bits::Flag(b) => b as u8,
        Bits::Number(n) => n,
    }
}

#[unsafe(no_mangle)]
pub fn local_bits(x: u8) -> u8 {
    let bits = if x == 0 { Bits::Flag(true) } else { Bits::Number(x) };
    match &bits {
        Bits::Flag(b) => *b as u8,
        Bits::Number(n) => *n,
    }
}

#[unsafe(no_mangle)]
pub fn explicit_reference(event: &Event) -> u32 {
    match event {
        &Event::Byte(n) => n as u32,
        &Event::Data { value: ref item, .. } => *item,
        _ => 4,
    }
}

#[unsafe(no_mangle)]
pub fn change_count(event: &mut Event, x: u16) {
    let &mut Event::Data { ref mut count, .. } = event else {
        return;
    };
    *count ^= x;
}

#[unsafe(no_mangle)]
pub fn local_update(n: u8) -> u8 {
    let mut bits = Bits::Number(n);
    if let Bits::Number(ref mut x) = bits {
        *x ^= 2;
    }
    match bits {
        Bits::Flag(_) => 0,
        Bits::Number(x) => x,
    }
}
