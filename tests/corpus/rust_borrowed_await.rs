#![no_std]
use core::{
    future::Future,
    pin::{Pin, pin},
    task::{Context, Poll},
};

#[repr(C)]
pub struct Step {
    pub value: u32,
    pub paused: bool,
}

impl Future for Step {
    type Output = u32;
    #[inline(always)]
    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<u32> {
        self.value = self.value.wrapping_add(3);
        if !self.paused {
            self.paused = true;
            Poll::Pending
        } else {
            self.paused = false;
            Poll::Ready(self.value)
        }
    }
}

#[unsafe(no_mangle)]
pub fn local_step(x: u32, cx: &mut Context<'_>) -> u32 {
    let mut f = pin!(async {
        let mut step = Step {
            value: x,
            paused: false,
        };
        let first = (&mut step).await;
        step.value ^= 37;
        let second = Pin::new(&mut step).await;
        first ^ second ^ step.value.wrapping_add(7)
    });
    if f.as_mut().poll(cx).is_ready() {
        return 0;
    }
    if f.as_mut().poll(cx).is_ready() {
        return 1;
    }
    match f.poll(cx) {
        Poll::Ready(y) => y,
        Poll::Pending => 2,
    }
}

#[unsafe(no_mangle)]
pub fn reborrow(step: &mut Step, cx: &mut Context<'_>) -> u32 {
    let mut f = pin!(async {
        let first = Pin::new(&mut *step).await;
        step.value ^= 89;
        let second = (&mut *step).await;
        first ^ second
    });
    if let Poll::Ready(y) = f.as_mut().poll(cx) {
        return y;
    }
    if let Poll::Ready(y) = f.as_mut().poll(cx) {
        return y;
    }
    match f.poll(cx) {
        Poll::Ready(y) => y,
        Poll::Pending => 3,
    }
}

#[unsafe(no_mangle)]
pub fn poll_once(step: &mut Step, cx: &mut Context<'_>) -> u32 {
    let f = pin!(async {
        step.value ^= 19;
        (&mut *step).await
    });
    let _ = f.poll(cx);
    42
}

#[unsafe(no_mangle)]
pub fn stored_pin(x: u32, cx: &mut Context<'_>) -> u32 {
    use core::pin::Pin as Pinned;
    let mut f = pin!(async move {
        let mut first = Step {
            value: x,
            paused: false,
        };
        let mut second = Step {
            value: x ^ 43,
            paused: false,
        };
        let saved = Pinned::new(&mut second);
        let a = (&mut first).await;
        let b = saved.await;
        a.wrapping_add(b)
    });
    if f.as_mut().poll(cx).is_ready() {
        return 4;
    }
    if f.as_mut().poll(cx).is_ready() {
        return 5;
    }
    match f.poll(cx) {
        Poll::Ready(y) => y,
        Poll::Pending => 6,
    }
}
