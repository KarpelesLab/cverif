#![no_std]
use core::{
    future::Future,
    pin::{Pin, pin},
    task::{Context, Poll},
};

#[repr(C)]
pub struct Delay<T, const N: usize> {
    value: T,
    tick: usize,
}

impl<T: Copy + Unpin, const N: usize> Future for Delay<T, N> {
    type Output = T;
    #[inline(never)]
    fn poll(mut self: Pin<&mut Delay<T, N>>, _: &mut Context<'_>) -> Poll<Self::Output> {
        if self.tick < N {
            self.tick += 1;
            return Poll::Pending;
        }
        let value: T = self.as_mut().get_mut().value;
        Poll::Ready(value)
    }
}

#[unsafe(no_mangle)]
pub fn step(x: u32, cx: &mut Context<'_>) -> u32 {
    let mut f = pin!(Delay::<u32, 1> { value: x ^ 73, tick: 0 });
    if f.as_mut().poll(cx).is_ready() {
        return 0;
    }
    match f.poll(cx) {
        Poll::Ready(v) => v,
        _ => 8,
    }
}

#[unsafe(no_mangle)]
pub fn small(x: u16, cx: &mut Context<'_>) -> u16 {
    let mut f: Delay<u16, 2> = Delay { value: x ^ 37, tick: 0 };
    let _ = Pin::new(&mut f).poll(cx);
    let _ = Pin::new(&mut f).poll(cx);
    match Pin::new(&mut f).poll(cx) {
        Poll::Ready(v) => v,
        _ => 9,
    }
}

#[unsafe(no_mangle)]
pub fn wait(x: u32, cx: &mut Context<'_>) -> u32 {
    let mut f = pin!(async {
        let a = Delay::<u32, 1> { value: x, tick: 0 }.await;
        a ^ 127
    });
    let _ = f.as_mut().poll(cx);
    match f.poll(cx) {
        Poll::Ready(n) => n,
        _ => 21,
    }
}
