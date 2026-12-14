#![no_std]

#[non_exhaustive]
#[repr(u32)]
pub enum State {
    Idle = 2,
    Busy = 4,
}

#[rustfmt::skip]
#[expect(unused_variables)]
#[unsafe(export_name = "error: crate-name appears twice")]
pub extern "C" fn diagnostic(x:u32, unused:u32) -> u32 { x ^ 3 }

#[unsafe(no_mangle)]
#[deprecated(note = "use the new entry point")]
pub fn plain(x: u32) -> u32 {
    x.rotate_left(State::Busy as u32)
}
