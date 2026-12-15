#![no_std]

const FLOOR: i8 = -10;
const CEILING: i8 = 7;

#[repr(u8)]
pub enum Reading {
    Missing,
    Level(i8),
}

#[unsafe(no_mangle)]
pub fn classify(v: Reading) -> u8 {
    match v {
        Reading::Level(..FLOOR) => 1,
        Reading::Level(n @ FLOOR..=CEILING) if n != 0 => n as u8,
        Reading::Level(FLOOR..=CEILING) => 18,
        Reading::Level(8..) => 2,
        Reading::Missing => 3,
    }
}

#[repr(i8)]
pub enum Mode {
    Manual = -4,
    Auto = 12,
}

#[repr(C, u8)]
pub enum Input {
    State { mode: Mode, ready: bool, value: u8 },
    Command(u8),
    Idle,
}

mod limits {
    pub const RESUME: u8 = 12;
}

use limits::RESUME;

#[unsafe(no_mangle)]
pub fn state(v: &Input) -> u8 {
    match v {
        Input::State { mode: Mode::Manual, ready: true, value } => *value,
        Input::State { ready: false, .. } => 11,
        Input::State { mode: Mode::Auto, .. } => 13,
        Input::Command(RESUME | 27 | b'A'..=b'Z') => 14,
        Input::Command(_) => 15,
        Input::Idle => 16,
    }
}

#[repr(u8)]
pub enum Event {
    Message(Input),
    Other(u32),
}

#[unsafe(no_mangle)]
pub fn adjust(e: &mut Event, delta: u8) -> u8 {
    if let Event::Message(Input::Command(n @ 8..=limits::RESUME)) = e {
        *n ^= delta;
        *n
    } else {
        42
    }
}

#[unsafe(no_mangle)]
pub fn raw(e: &Event) -> bool {
    matches!(e, Event::Other(0x8000_0000..=u32::MAX))
}

#[repr(u16)]
pub enum Text {
    Letter(char),
    End,
}

#[unsafe(no_mangle)]
pub fn plane(v: &Text) -> u8 {
    match v {
        Text::Letter(..='\u{d7ff}') => 4,
        Text::Letter('\u{e000}'..) => 5,
        Text::End => 6,
    }
}

#[repr(u32)]
pub enum Wide {
    Code(u64),
    Other,
}

#[unsafe(no_mangle)]
pub fn upper(v: &Wide) -> u8 {
    const SPLIT: u64 = 0x8000_0000_0000_0000;
    match v {
        Wide::Code(..SPLIT) => 1,
        Wide::Code(SPLIT..) => 2,
        Wide::Other => 0,
    }
}
