#![no_std]
use core::{
    future::Future,
    pin::pin,
    task::{Context, Poll},
};

mod work {
    use core::{future::poll_fn, task::Poll};

    pub async fn select<T, const INVERT: bool>(a: T, b: T, pick: bool) -> T {
        if pick ^ INVERT { a } else { b }
    }

    pub async fn defer<T>(x: T) -> T {
        let mut first = true;
        poll_fn(move |_| {
            if first {
                first = false;
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        })
        .await;
        x
    }

    pub async fn combine<T>(x: T, y: T) -> T
    where
        T: core::ops::BitXor<Output = T>,
    {
        let left = defer(x);
        let right = defer::<T>(y);
        left.await ^ right.await
    }
}

#[unsafe(no_mangle)]
pub fn stored(mut x: u32, cx: &mut Context<'_>) -> u32 {
    let future = work::select::<u32, true>(x, x ^ 31, x == 2);
    x = 3;
    match pin!(future).poll(cx) {
        Poll::Ready(y) => y ^ x,
        Poll::Pending => 4,
    }
}

#[unsafe(no_mangle)]
pub fn nested(x: u16, cx: &mut Context<'_>) -> u16 {
    let mut f = pin!(work::combine(x, 17u16));
    if f.as_mut().poll(cx).is_ready() {
        return 9;
    }
    if f.as_mut().poll(cx).is_ready() {
        return 8;
    }
    match f.poll(cx) {
        Poll::Ready(y) => y,
        Poll::Pending => 7,
    }
}

#[unsafe(no_mangle)]
pub fn partial(x: u8, cx: &mut Context<'_>) -> u8 {
    let f = pin!(async {
        let choice = work::select::<_, false>(x, 47u8, x == 5);
        choice.await
    });
    match f.poll(cx) {
        Poll::Ready(y) => y,
        Poll::Pending => 0,
    }
}
