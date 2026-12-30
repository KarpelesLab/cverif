#![no_std]

use core::convert::AsMut as Output;

#[repr(C)]
pub struct Buffer {
    first: [u8; 4],
    last: [u8; 4],
}

impl AsRef<[u8]> for Buffer {
    fn as_ref(&self) -> &[u8] {
        &self.first
    }
}

impl Output<[u8]> for Buffer {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.last
    }
}

#[unsafe(no_mangle)]
pub fn read(b: &Buffer) -> u8 {
    b.as_ref()[2]
}

#[unsafe(no_mangle)]
pub fn write(b: &mut Buffer, value: u8) {
    b.as_mut()[1] = value;
}

#[unsafe(no_mangle)]
pub fn qualified(b: &Buffer) -> u8 {
    <Buffer as core::convert::AsRef<[u8]>>::as_ref(b)[3]
}
