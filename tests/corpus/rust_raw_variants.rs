#![no_std]
use core::task::Poll;

#[unsafe(no_mangle)]
pub fn maybe_ptr(x: *const u32, live: bool) -> Option<*const u32> {
    if live { Some(x) } else { None }
}

#[unsafe(no_mangle)]
pub fn classify(x: Option<*mut u8>) -> u32 {
    match x {
        Some(p) => if p.is_null() { 3 } else { 7 },
        None => 11,
    }
}

#[unsafe(no_mangle)]
pub fn choose_ptr(x: Option<*mut u32>, y: *mut u32) -> *mut u32 {
    x.unwrap_or(y)
}

#[unsafe(no_mangle)]
pub fn advance(x: Option<*const u16>) -> Option<*const u16> {
    Some(x?.wrapping_add(2))
}

#[unsafe(no_mangle)]
pub fn write_ptr(x: Option<*mut u32>, n: u32) {
    if let Some(p) = x {
        if !p.is_null() {
            unsafe { *p = n ^ 17; }
        }
    }
}

#[unsafe(no_mangle)]
pub fn from_result(x: Result<*const u16, ()>) -> Option<*const u16> {
    x.ok()
}

#[unsafe(no_mangle)]
pub fn swapped(x: Result<(), *const u8>) -> Result<*const u8, ()> {
    match x {
        Ok(()) => Err(()),
        Err(p) => Ok(p),
    }
}

#[unsafe(no_mangle)]
pub fn ptr_result(x: Result<*const u16, u32>) -> u32 {
    match x {
        Ok(p) => p as u32,
        Err(e) => e ^ 19,
    }
}

#[unsafe(no_mangle)]
pub fn narrow_error(x: Result<*const u8, u8>) -> u32 {
    match x {
        Ok(ptr) => ptr as u32,
        Err(e) => (e as u32) ^ 23,
    }
}

#[unsafe(no_mangle)]
pub fn success(x: bool, p: *mut u32, q: *mut u32) -> Result<*mut u32, *mut u32> {
    if x { Ok(p) } else { Err(q) }
}

#[unsafe(no_mangle)]
pub fn ready_ptr(p: *mut u8, ready: bool) -> Poll<*mut u8> {
    if ready { Poll::Ready(p) } else { Poll::Pending }
}

#[unsafe(no_mangle)]
pub fn poll_ptr(x: Poll<*const u32>) -> u32 {
    match x {
        Poll::Ready(p) => p as u32,
        Poll::Pending => 37,
    }
}

#[unsafe(no_mangle)]
pub fn stack_ptr(a: u32, b: u32, c: u32, x: Option<*const u8>) -> u32 {
    a ^ b ^ c ^ match x { None => 53, Some(ptr) => ptr as u32 }
}
