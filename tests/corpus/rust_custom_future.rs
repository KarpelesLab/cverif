#![no_std]
use core::{
    future::Future,
    pin::{Pin, pin},
    task::{Context, Poll},
};

mod steps {
    use core::{
        future::Future as Task,
        pin::Pin as Pinned,
        task::{Context as Cx, Poll as State},
    };
    const STEP: u32 = 13;
    #[repr(C)]
    pub struct Once {
        pub word: u32,
        pub first: bool,
    }

    impl Task for Once {
        type Output = u32;
        #[inline(never)]
        fn poll(mut self: Pinned<&mut Self>, _: &mut Cx<'_>) -> State<Self::Output> {
            if self.first {
                self.first = false;
                self.word = self.word.wrapping_add(STEP);
                return State::Pending;
            }
            State::Ready(self.word.swap_bytes())
        }
    }
}

#[unsafe(no_mangle)]
pub fn direct(x: u32, cx: &mut Context<'_>) -> u32 {
    let mut f = pin!(steps::Once {
        word: x ^ 3,
        first: true
    });
    if f.as_mut().poll(cx).is_ready() {
        return 0;
    }
    match f.poll(cx) {
        Poll::Ready(n) => n,
        Poll::Pending => 1,
    }
}

#[unsafe(no_mangle)]
pub fn delayed(x: u32, cx: &mut Context<'_>) -> u32 {
    let mut f = pin!(async {
        let next = steps::Once { word: x, first: true };
        let a = next.await;
        let b = steps::Once { word: a, first: true }.await;
        a ^ b ^ 27
    });
    loop {
        if let Poll::Ready(y) = f.as_mut().poll(cx) {
            return y;
        }
    }
}

#[repr(C)]
struct Counter(u32);

impl Future for Counter {
    type Output = u32;
    #[inline(never)]
    fn poll(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.as_mut().get_mut();
        this.0 = this.0.wrapping_add(1);
        Poll::Ready(this.0)
    }
}

#[unsafe(no_mangle)]
pub fn repoll(x: u32, cx: &mut Context<'_>) -> u32 {
    let start = Counter(x);
    let mut f = pin!(start);
    let Poll::Ready(a) = f.as_mut().poll(cx) else {
        return 0;
    };
    match f.poll(cx) {
        Poll::Ready(b) => a ^ b ^ 123,
        Poll::Pending => 2,
    }
}
