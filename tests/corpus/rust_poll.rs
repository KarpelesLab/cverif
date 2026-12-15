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

#[unsafe(no_mangle)]
pub fn task_ready(x: u32) -> u32 {
    use core::task::ready as require;
    let step = || {
        let p = if x == 3 { Pending } else { Ready(x) };
        let v = require!(p);
        Ready(v.wrapping_add(19))
    };
    match step() {
        Ready(n) => n,
        Pending => 13,
    }
}

#[unsafe(no_mangle)]
pub fn poll_try(x: u32) -> u32 {
    let step = || -> Poll<Result<u32, u32>> {
        let p: Poll<Result<u32, u32>> = if x == 9 {
            Pending
        } else {
            Ready(x.checked_add(3).ok_or(11u32))
        };
        let q = p?;
        let n = match q {
            Pending => 5,
            Ready(y) => y.reverse_bits(),
        };
        Ready(Ok(n))
    };
    match step() {
        Ready(Ok(n)) => n,
        Ready(Err(e)) => e ^ 31,
        Pending => 23,
    }
}

#[unsafe(no_mangle)]
pub fn ready_try(x: u32) -> u32 {
    let step = || -> Poll<Result<u32, u32>> {
        let p = if x == 7 {
            Pending
        } else {
            Ready(x.checked_add(8).ok_or(12u32))
        };
        let n = core::task::ready!(p)?;
        Ready(Ok(n ^ 15))
    };
    match step() {
        Ready(Ok(n)) => n,
        Ready(Err(e)) => e,
        Pending => 25,
    }
}

#[unsafe(no_mangle)]
pub fn stream_poll(x: u32) -> u32 {
    let step = || -> Poll<Option<Result<u32, u32>>> {
        let p: Poll<Option<Result<u32, u32>>> = if x == 1 {
            Pending
        } else if x == 2 {
            Ready(None)
        } else {
            Ready(Some(x.checked_add(4).ok_or(15u32)))
        };
        let q = p.map_ok(|y| y.swap_bytes()).map_err(|e| e ^ 127)?;
        match q {
            Ready(Some(v)) => Ready(Some(Ok(v ^ 41))),
            Ready(None) => Ready(None),
            Pending => Pending,
        }
    };
    match step() {
        Ready(Some(Ok(n))) => n,
        Ready(Some(Err(e))) => e,
        Ready(None) => 3,
        Pending => 22,
    }
}

#[unsafe(no_mangle)]
pub fn map_result(x: u32) -> u32 {
    let mut count = 0u32;
    let p = if x == 8 {
        Pending
    } else {
        Ready(x.checked_add(6).ok_or(21u32))
    };
    let q = p.map_ok(|v| {
        count ^= 13;
        v.reverse_bits()
    }).map_err(|e| {
        count ^= 3;
        e ^ 4
    });
    let value = match q {
        Ready(Ok(n)) => n,
        Ready(Err(e)) => e,
        Pending => 2,
    };
    value ^ count
}
