//! `Future` is in the prelude from Rust 2024 on. `poll` on a pin is then
//! `Future::poll`, which takes the pin as it is. Before, with no import of
//! the trait, it is the `poll` of the future's own type.
#![no_std]

use core::pin::Pin;
use core::task::{Context, Poll};

#[repr(C)]
pub struct Delay {
    value: u32,
    ticks: u32,
}

impl core::future::Future for Delay {
    type Output = u32;

    #[inline(always)]
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<u32> {
        Poll::Ready(self.value.wrapping_add(100))
    }
}

impl Delay {
    #[inline(always)]
    pub fn poll(&mut self, _cx: &mut Context<'_>) -> Poll<u32> {
        Poll::Ready(self.value.wrapping_add(1))
    }
}

#[unsafe(no_mangle)]
pub fn run(x: u32, cx: &mut Context<'_>) -> u32 {
    let mut delay = Delay { value: x, ticks: 0 };
    let mut pinned = Pin::new(&mut delay);
    match pinned.poll(cx) {
        Poll::Ready(value) => value,
        Poll::Pending => 0,
    }
}
