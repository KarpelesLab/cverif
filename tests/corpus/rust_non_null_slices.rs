#![no_std]
use core::ptr::NonNull;
use core::num::NonZeroUsize;

#[unsafe(no_mangle)]
pub fn make(data: NonNull<u32>, n: usize) -> NonNull<[u32]> {
    NonNull::slice_from_raw_parts(data, n)
}

#[unsafe(no_mangle)]
pub fn length(view: NonNull<[u16]>) -> usize {
    view.len()
}

#[unsafe(no_mangle)]
pub fn empty(view: NonNull<[u8]>) -> bool {
    view.is_empty()
}

#[unsafe(no_mangle)]
pub fn huge(view: NonNull<[u32]>) -> bool {
    view.len() == usize::MAX
}

#[unsafe(no_mangle)]
pub fn address(view: NonNull<[u16]>) -> usize {
    view.addr().get() & 1
}

#[unsafe(no_mangle)]
pub fn offset(view: NonNull<[u32]>) -> NonNull<u8> {
    view.cast::<u8>()
}

#[unsafe(no_mangle)]
pub fn cast(view: NonNull<[u32]>) -> NonNull<u16> {
    view.cast()
}

#[unsafe(no_mangle)]
pub fn from_borrow(view: &[u16]) -> NonNull<[u16]> {
    NonNull::from(view)
}

#[unsafe(no_mangle)]
pub fn mutable_borrow(view: &mut [u32]) -> NonNull<[u32]> {
    view.into()
}

#[unsafe(no_mangle)]
pub fn dangling(n: usize) -> NonNull<[u8]> {
    NonNull::slice_from_raw_parts(NonNull::dangling(), n)
}

type Slice = NonNull<[u16]>;

#[unsafe(no_mangle)]
pub fn typed(n: usize) -> Slice {
    Slice::slice_from_raw_parts(NonNull::dangling(), n)
}

#[unsafe(no_mangle)]
pub fn swap_address(view: NonNull<[u32]>, addr: NonZeroUsize) -> NonNull<[u32]> {
    view.with_addr(addr)
}

#[unsafe(no_mangle)]
pub fn mapped(view: NonNull<[u16]>, addr: NonZeroUsize) -> NonNull<[u16]> {
    view.map_addr(|original| original.min(addr))
}

#[unsafe(no_mangle)]
pub unsafe fn first(view: NonNull<[u8]>) -> u8 {
    if view.is_empty() { 17 } else { unsafe { view.as_ref()[0] } }
}

#[unsafe(no_mangle)]
pub unsafe fn change(mut view: NonNull<[u16]>) {
    if !view.is_empty() { unsafe { view.as_mut()[0] = 8; } }
}

#[unsafe(no_mangle)]
pub fn explicit(data: NonNull<u32>, n: usize) -> usize {
    let p = NonNull::<[u32]>::slice_from_raw_parts(data, n);
    p.len() ^ p.expose_provenance().get()
}

#[unsafe(no_mangle)]
pub fn effects(data: NonNull<u16>, counter: &mut usize) -> usize {
    let p = NonNull::slice_from_raw_parts({ *counter = 4; data }, { *counter = (*counter).wrapping_mul(2); *counter });
    p.len() + p.len()
}

#[unsafe(no_mangle)]
pub fn raw_data(view: NonNull<[u16]>) -> *mut u16 {
    view.as_ptr() as *mut u16
}

#[unsafe(no_mangle)]
pub fn raw_length(view: NonNull<[u32]>) -> usize {
    let raw = view.as_ptr();
    raw.len()
}

#[unsafe(no_mangle)]
pub fn raw_cast(view: NonNull<[u32]>) -> *mut u8 {
    view.as_ptr().cast::<u8>()
}

#[unsafe(no_mangle)]
pub unsafe fn advanced(view: NonNull<[u32]>) -> NonNull<[u32]> {
    unsafe { view.byte_add(8) }
}
