#![no_std]
use core::ptr::NonNull;
use core::num::NonZeroUsize;

#[unsafe(no_mangle)]
pub fn dangling_word() -> NonNull<u32> {
    NonNull::dangling()
}

#[unsafe(no_mangle)]
pub fn aligned_address() -> usize {
    NonNull::<[u16; 8]>::dangling().addr().get()
}

#[repr(C, align(16))]
pub struct Aligned(u8);

type Pointer = NonNull<Aligned>;

#[unsafe(no_mangle)]
pub fn alias() -> usize {
    Pointer::dangling().expose_provenance().get()
}

#[unsafe(no_mangle)]
pub fn address(n: NonZeroUsize) -> NonNull<u16> {
    NonNull::without_provenance(n)
}

#[unsafe(no_mangle)]
pub fn exposed(p: NonNull<u32>) -> NonNull<u8> {
    let n = p.expose_provenance();
    NonNull::with_exposed_provenance(n)
}

#[unsafe(no_mangle)]
pub fn annotated(n: NonZeroUsize) -> usize {
    let p: NonNull<u8> = NonNull::without_provenance(n);
    p.addr().get() ^ 1
}

#[unsafe(no_mangle)]
pub fn inferred(c: bool, p: NonNull<u64>) -> NonNull<u64> {
    if c { p } else { NonNull::dangling() }
}

#[unsafe(no_mangle)]
pub fn local() -> NonNull<()> {
    let p = NonNull::dangling();
    p
}

#[unsafe(no_mangle)]
pub fn cast_pointer(p: NonNull<u32>) -> NonNull<u8> {
    p.cast()
}

#[unsafe(no_mangle)]
pub unsafe fn roundtrip(p: NonNull<u32>) -> u32 {
    let q = NonNull::<u32>::with_exposed_provenance(p.expose_provenance());
    unsafe { q.read() }
}

#[unsafe(no_mangle)]
pub fn optional() -> Option<NonNull<u64>> {
    Some(NonNull::dangling())
}
