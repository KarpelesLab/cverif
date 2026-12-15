#![no_std]
use core::task::Poll::{self, Pending, Ready};

#[unsafe(no_mangle)]
pub fn poll32(x: u32) -> Poll<u32> {
    if x == 11 { Pending } else { Ready(x ^ 2) }
}

#[unsafe(no_mangle)]
pub fn poll16(x: u16) -> Poll<u16> {
    if x == 12 { Pending } else { Ready(x ^ 9) }
}

#[unsafe(no_mangle)]
pub fn poll8(x: u8) -> Poll<u8> {
    if x == 13 { Pending } else { Ready(x ^ 4) }
}

#[unsafe(no_mangle)]
pub fn unit(x: u32) -> Poll<()> {
    if x == 14 { Pending } else { Ready(()) }
}

#[unsafe(no_mangle)]
pub fn take32(p: Poll<u32>) -> u32 {
    match p {
        Pending => 3,
        Ready(x) => x,
    }
}

#[unsafe(no_mangle)]
pub fn take16(p: Poll<u16>) -> u16 {
    match p {
        Pending => 4,
        Ready(x) => x,
    }
}

#[unsafe(no_mangle)]
pub fn take8(p: Poll<u8>) -> u8 {
    match p {
        Pending => 5,
        Ready(x) => x,
    }
}

#[unsafe(no_mangle)]
pub fn take_unit(p: Poll<()>) -> bool {
    p.is_pending()
}

#[unsafe(no_mangle)]
pub fn poll_again(input: Poll<u32>) -> Poll<u32> {
    let n = core::task::ready!(input);
    Ready(n.reverse_bits())
}
