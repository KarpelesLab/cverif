#![no_std]
use core::task::Poll::{self, Pending, Ready};

#[unsafe(no_mangle)]
pub fn select(x: u32) -> u32 {
    let p = if x & 1 == 0 { Ready(x) } else { Pending };
    match p {
        Poll::Ready(y) if y != 0 => y.reverse_bits(),
        Ready(_) => 1,
        Pending => 17,
    }
}

#[unsafe(no_mangle)]
pub fn wait(x: u32) -> bool {
    let p: Poll<u8> = if x == 4 { Poll::Pending } else { Ready(5) };
    p.is_pending()
}

#[unsafe(no_mangle)]
pub fn check(x: u32) -> u32 {
    let p = if x == 5 { Poll::<u32>::Pending } else { Ready(x) };
    let Ready(y) = p else {
        return 9;
    };
    y
}

#[unsafe(no_mangle)]
pub fn unit(mut x: u32) -> u32 {
    let p = Poll::Ready({
        x ^= 1;
    });
    if p.is_ready() { x } else { 0 }
}
