#![no_std]
use core::ptr::NonNull;

#[unsafe(no_mangle)]
pub fn address(p: NonNull<u32>) -> usize {
    p.addr().get()
}

#[unsafe(no_mangle)]
pub fn reference(x: &u32) -> NonNull<u32> {
    x.into()
}

#[unsafe(no_mangle)]
pub fn local(x: &mut u32) -> NonNull<u8> {
    let saved: NonNull<u32> = NonNull::from(x);
    saved.cast::<u8>()
}

#[unsafe(no_mangle)]
pub extern "C" fn maybe(p: *mut u32) -> Option<NonNull<u32>> {
    NonNull::new(p)
}

#[unsafe(no_mangle)]
pub fn choose(input: Option<NonNull<u32>>, fallback: NonNull<u32>) -> NonNull<u32> {
    input.unwrap_or(fallback)
}

#[unsafe(no_mangle)]
pub fn mapped(input: Option<NonNull<u32>>) -> Option<NonNull<u8>> {
    input.map(|p| p.cast::<u8>())
}

#[unsafe(no_mangle)]
pub unsafe fn unchecked(p: *mut u32) -> NonNull<u32> {
    unsafe { NonNull::new_unchecked(p) }
}

#[unsafe(no_mangle)]
pub unsafe fn read_at(p: NonNull<u16>) -> u16 {
    unsafe { p.add(2).read() }
}

#[unsafe(no_mangle)]
pub extern "C" fn raw(input: Option<NonNull<u32>>) -> *mut u32 {
    match input {
        Some(p) => p.as_ptr(),
        None => core::ptr::null_mut::<u32>(),
    }
}

#[unsafe(no_mangle)]
pub unsafe fn bump(mut p: NonNull<u32>) {
    unsafe {
        let value = p.as_mut();
        *value = (*value).wrapping_add(7);
    }
}

#[repr(C)]
pub struct Pair {
    a: u32,
    b: u32,
}

#[unsafe(no_mangle)]
pub unsafe fn member(p: NonNull<Pair>) -> u32 {
    unsafe { p.as_ref().b }
}

#[unsafe(no_mangle)]
pub fn address_from(p: NonNull<u16>, q: NonNull<u16>) -> NonNull<u16> {
    p.with_addr(q.addr())
}

#[unsafe(no_mangle)]
pub fn larger_address(p: NonNull<u16>, q: NonNull<u16>) -> NonNull<u16> {
    p.map_addr(|n| n.max(q.addr()))
}

#[unsafe(no_mangle)]
#[inline(never)]
pub unsafe fn next(p: NonNull<u32>) -> NonNull<u32> {
    unsafe { p.add(1) }
}

#[unsafe(no_mangle)]
pub unsafe fn linked(p: NonNull<u32>) -> NonNull<u32> {
    unsafe { next(p).add(3) }
}

type Handle = NonNull<u16>;

#[unsafe(no_mangle)]
pub extern "C" fn missing(p: Option<Handle>) -> bool {
    p.is_none()
}

#[unsafe(no_mangle)]
pub extern "C" fn erased(x: NonNull<u32>, y: NonNull<u32>) -> NonNull<()> {
    x.min(y).cast::<()>()
}

#[unsafe(no_mangle)]
pub unsafe fn distance(x: NonNull<u16>, y: NonNull<u16>) -> isize {
    unsafe { x.offset_from(y) }
}
