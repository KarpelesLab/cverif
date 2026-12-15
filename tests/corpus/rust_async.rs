#![no_std]
use core::{
    future::{Future, pending, poll_fn, ready},
    pin::pin,
    task::{Context, Poll, Waker},
};

mod task {
    use core::future::ready;
    const MASK: u32 = 5;
    pub async fn fun(x: u32) -> u32 {
        let a = ready(x).await;
        if a == 3 {
            return 21;
        }
        a ^ MASK
    }
}

async fn flip(x: u32) -> u32 {
    task::fun(!x).await.reverse_bits()
}

#[unsafe(no_mangle)]
pub fn run(x: u32) -> u32 {
    let mut cx = Context::from_waker(Waker::noop());
    let future = pin!(flip(x));
    match future.poll(&mut cx) {
        Poll::Ready(y) => y,
        Poll::Pending => 0,
    }
}

#[unsafe(no_mangle)]
pub fn capture(mut x: u32) -> u32 {
    let mut cx = Context::from_waker(Waker::noop());
    let future = pin!(async move {
        let v = ready(x).await;
        v.swap_bytes()
    });
    x = 66;
    if let Poll::Ready(y) = future.poll(&mut cx) {
        y
    } else {
        x
    }
}

#[unsafe(no_mangle)]
pub fn pending_or_ready(x: u32) -> u32 {
    let mut cx = Context::from_waker(Waker::noop());
    let future = pin!(async {
        if x == 7 {
            pending::<()>().await;
        }
        x ^ 3
    });
    match future.poll(&mut cx) {
        Poll::Pending => 11,
        Poll::Ready(y) => y,
    }
}

#[unsafe(no_mangle)]
pub fn twice(x: u32) -> u32 {
    let mut cx = Context::from_waker(Waker::noop());
    let mut future = pin!(async {
        let mut once = true;
        let before = x.wrapping_add(17);
        let y = poll_fn(move |_| {
            if once {
                once = false;
                Poll::Pending
            } else {
                Poll::Ready(before)
            }
        })
        .await;
        y ^ 13
    });
    if future.as_mut().poll(&mut cx).is_ready() {
        return 0;
    }
    match future.poll(&mut cx) {
        Poll::Ready(v) => v,
        Poll::Pending => 1,
    }
}

async fn pause(word: u32) -> u32 {
    let mut first = true;
    poll_fn(move |_| {
        if first {
            first = false;
            Poll::Pending
        } else {
            Poll::Ready(word)
        }
    })
    .await
}

#[unsafe(no_mangle)]
pub fn two_pauses(x: u32) -> u32 {
    let mut cx = Context::from_waker(Waker::noop());
    let mut f = pin!(async {
        let a = pause(x.swap_bytes()).await;
        let b = pause(a.wrapping_add(1)).await;
        a ^ b
    });
    if f.as_mut().poll(&mut cx).is_ready() {
        return 3;
    }
    if f.as_mut().poll(&mut cx).is_ready() {
        return 2;
    }
    match f.poll(&mut cx) {
        Poll::Ready(v) => v,
        _ => 1,
    }
}

#[unsafe(no_mangle)]
pub fn executor_loop(mut x: u32) -> u32 {
    let mut cx = Context::from_waker(Waker::noop());
    let mut f = pin!(async {
        x ^= 0x123;
        pause(x).await.reverse_bits()
    });
    loop {
        if let Poll::Ready(y) = f.as_mut().poll(&mut cx) {
            return y;
        }
    }
}

async fn combine(a: u32, b: u32) -> u32 {
    a ^ b
}

#[unsafe(no_mangle)]
pub fn argument_order(mut x: u32) -> u32 {
    let mut cx = Context::from_waker(Waker::noop());
    let f = pin!(combine(x, {
        x = x.swap_bytes();
        x
    }));
    x = x.wrapping_add(1);
    match f.poll(&mut cx) {
        Poll::Ready(v) => v ^ x,
        _ => x,
    }
}

#[unsafe(no_mangle)]
pub fn supplied_context(x: u32, cx: &mut Context<'_>) -> u32 {
    let p = pin!(async move { ready(x).await.rotate_left(5) }).poll(cx);
    match p {
        Poll::Ready(v) => v,
        Poll::Pending => 9,
    }
}

#[unsafe(no_mangle)]
pub fn pin_later(mut x: u32) -> u32 {
    let mut cx = Context::from_waker(Waker::noop());
    let f = async move { x.wrapping_add(3) };
    x = x.swap_bytes();
    let f = pin!(f);
    match f.poll(&mut cx) {
        Poll::Ready(v) => v ^ x,
        Poll::Pending => 9,
    }
}

#[unsafe(no_mangle)]
pub fn poll_callback(mut x: u32) -> u32 {
    let mut cx = Context::from_waker(Waker::noop());
    let mut f = pin!(poll_fn(move |_| {
        x = x.wrapping_add(1);
        Poll::Ready(x)
    }));
    let Poll::Ready(left) = f.as_mut().poll(&mut cx) else {
        return 0;
    };
    match f.poll(&mut cx) {
        Poll::Ready(right) => left ^ right,
        Poll::Pending => 0,
    }
}

#[unsafe(no_mangle)]
pub fn delay_pin(mut x: u32) -> u32 {
    let mut cx = Context::from_waker(Waker::noop());
    let f = task::fun({
        x ^= 3;
        x
    });
    x = x.swap_bytes();
    match pin!(f).poll(&mut cx) {
        Poll::Ready(y) => x ^ y,
        _ => 0,
    }
}

async fn maybe(x: u32) -> Option<u32> {
    let y = ready(x.checked_add(1)).await?;
    Some(y ^ 3)
}

#[unsafe(no_mangle)]
pub fn from_option(x: u32, cx: &mut Context<'_>) -> u32 {
    match pin!(maybe(x)).poll(cx) {
        Poll::Ready(result) => result.unwrap_or(29),
        _ => 17,
    }
}

async fn result(x: u32) -> Result<u32, u32> {
    if x == 4 {
        pending::<()>().await;
    }
    let y = ready(x.checked_add(2).ok_or(11u32)).await?;
    Ok(y.swap_bytes())
}

#[unsafe(no_mangle)]
pub fn from_result(x: u32, cx: &mut Context<'_>) -> u32 {
    match pin!(result(x)).poll(cx).map(|r| r.unwrap_or(1)) {
        Poll::Ready(y) => y,
        Poll::Pending => 6,
    }
}

#[unsafe(no_mangle)]
pub fn poll_pair(x: u32, cx: &mut Context<'_>) -> u32 {
    let f = pin!(async {
        if x == 0 {
            pending::<()>().await;
        }
        (x, x.swap_bytes())
    });
    match f.poll(cx).map(|(a, b)| a ^ b) {
        Poll::Ready(y) => y,
        Poll::Pending => 9,
    }
}

#[unsafe(no_mangle)]
pub fn nested_result(x: u32, cx: &mut Context<'_>) -> u32 {
    match pin!(result(x)).poll(cx) {
        Poll::Ready(Ok(y)) if y == 0 => 2,
        Poll::Ready(Err(e)) => e.reverse_bits(),
        Poll::Ready(Ok(y)) => y,
        Poll::Pending => 8,
    }
}

#[unsafe(no_mangle)]
pub fn nested_option(x: u32) -> u32 {
    let p: Poll<Option<u32>> = if x == 3 {
        Poll::Pending
    } else {
        Poll::Ready(x.checked_add(4))
    };
    if let Poll::Ready(Some(v)) = p { v } else { 0 }
}

#[unsafe(no_mangle)]
pub fn deferred(x: u32, cx: &mut Context<'_>) -> u32 {
    let mut f = pin!(async {
        let mut value = x;
        let a = pause(value);
        value = value.swap_bytes();
        let b = async move { value.reverse_bits() };
        let c = ready(value);
        value = value.wrapping_add(2);
        let y = a.await;
        let z = b.await;
        y ^ z ^ c.await ^ value
    });
    if f.as_mut().poll(cx).is_ready() {
        return 0;
    }
    match f.poll(cx) {
        Poll::Ready(v) => v,
        _ => 9,
    }
}

#[unsafe(no_mangle)]
pub fn qualified_poll(x: u32) -> u32 {
    let waker = Waker::noop();
    let mut future = pin!(pause(x.reverse_bits()));
    if Future::poll(future.as_mut(), &mut Context::from_waker(waker)).is_ready() {
        return 1;
    }
    let mut cx = Context::from_waker(waker);
    match core::future::Future::poll(future, &mut cx) {
        Poll::Ready(v) => v ^ 33,
        _ => 0,
    }
}

#[unsafe(no_mangle)]
pub fn block_imports(x: u32) -> u32 {
    use core::{
        future::{Future as PollFuture, ready as immediate},
        pin::pin as scoped_pin,
        task::{Context as Cx, Poll::{Pending as Wait, Ready as Done}, Waker as Wake},
    };
    let mut ctx = Cx::from_waker(Wake::noop());
    let f = scoped_pin!(async move {
        use core::cmp::max as greater;
        let n = immediate(x).await;
        greater(n, 19u32)
    });
    match PollFuture::poll(f, &mut ctx) {
        Done(n) => n,
        Wait => 0,
    }
}
