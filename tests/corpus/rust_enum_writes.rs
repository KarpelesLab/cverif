#![no_std]

#[repr(u8)]
pub enum Event {
    Idle = 3,
    Flag(bool),
    Byte(u8) = 11,
    Word(u32) = 18,
    Frame { kind: u8, count: u16, data: u32 } = 22,
}

#[unsafe(no_mangle)]
pub fn set_idle(e: &mut Event) {
    *e = Event::Idle;
}

#[unsafe(no_mangle)]
pub fn set_byte(e: &mut Event, n: u8) {
    *e = Event::Byte(n);
}

#[unsafe(no_mangle)]
pub fn set_word(e: &mut Event, n: u32) {
    *e = Event::Word(n);
}

#[unsafe(no_mangle)]
pub fn set_frame(e: &mut Event, data: u32, count: u16, kind: u8) {
    *e = Event::Frame { data, count, kind };
}

#[unsafe(no_mangle)]
pub fn choose_event(e: &mut Event, n: u8) {
    *e = if n == 0 { Event::Idle } else { Event::Byte(n) };
}

#[unsafe(no_mangle)]
pub fn update(e: &mut Event) {
    *e = match *e {
        Event::Word(n) => Event::Word(n.wrapping_add(1)),
        Event::Frame { data, .. } => Event::Word(data),
        _ => Event::Idle,
    };
}

#[repr(C, i16)]
pub enum Code {
    Ok(u32) = -5,
    Error(u8) = 21,
    Clear,
}

#[unsafe(no_mangle)]
pub fn store_error(code: &mut Code, n: u8) {
    *code = Code::Error(n);
}

#[unsafe(no_mangle)]
pub fn store_ok(code: &mut Code, n: u32) {
    *code = Code::Ok(n);
}

#[derive(Clone, Copy)]
#[repr(u8)]
pub enum Bits {
    Flag(bool),
    Byte(u8),
    None,
    Long(u32),
}

#[unsafe(no_mangle)]
pub fn copy_enum(dst: &mut Bits, src: &Bits) {
    *dst = *src;
}

#[unsafe(no_mangle)]
pub fn replace_local(x: u32, y: u32) -> u32 {
    let mut current = Event::Word(x);
    let p = &mut current;
    *p = Event::Frame {
        kind: 4,
        count: 3,
        data: y,
    };
    match current {
        Event::Frame { kind, data, .. } => data ^ (kind as u32),
        _ => x,
    }
}

#[unsafe(no_mangle)]
pub fn replace_twice(e: &mut Event, n: u32) {
    *e = Event::Word(n);
    *e = Event::Idle;
}

fn destination<'a>(e: &'a mut Event, x: &mut u32) -> &'a mut Event {
    *x = (*x).wrapping_add(3);
    e
}

#[unsafe(no_mangle)]
pub fn assignment_order(e: &mut Event, mut x: u32) -> u32 {
    *destination(e, &mut x) = Event::Word({
        x = x.wrapping_mul(2);
        x
    });
    x
}
