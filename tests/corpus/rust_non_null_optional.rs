#![no_std]

use core::ptr::NonNull;

type Slice = NonNull<[u32]>;
type Maybe = Option<Slice>;

#[unsafe(no_mangle)]
pub fn optional(p: NonNull<u32>, n: usize, yes: bool) -> Option<NonNull<[u32]>> {
    if yes {
        Some(NonNull::slice_from_raw_parts(p, n))
    } else {
        None
    }
}

#[unsafe(no_mangle)]
pub fn missing() -> Option<NonNull<[u8]>> {
    None
}

#[unsafe(no_mangle)]
pub fn identity(view: Maybe) -> Maybe {
    view
}

#[unsafe(no_mangle)]
pub fn present(view: Option<NonNull<[u16]>>) -> bool {
    view.is_some()
}

#[unsafe(no_mangle)]
pub fn length(view: Maybe) -> usize {
    match view {
        Some(v) => v.len(),
        None => 19,
    }
}

#[unsafe(no_mangle)]
pub fn choose(view: Option<Slice>, fallback: Slice) -> Slice {
    view.unwrap_or(fallback)
}

#[unsafe(no_mangle)]
pub fn local(data: NonNull<u32>, n: usize) -> usize {
    let view: Option<NonNull<[u32]>> = Some(NonNull::slice_from_raw_parts(data, n));
    view.unwrap_or(NonNull::slice_from_raw_parts(data, 1)).len()
}

#[unsafe(no_mangle)]
pub fn max_length(view: Maybe) -> bool {
    view.is_some_and(|p| p.len() == usize::MAX)
}

#[unsafe(no_mangle)]
pub fn remap(view: Maybe) -> Option<NonNull<[u8]>> {
    view.map(|p| NonNull::slice_from_raw_parts(p.cast::<u8>(), p.len()))
}

#[unsafe(no_mangle)]
pub fn address(view: Maybe) -> Option<NonNull<u32>> {
    Some(view?.cast::<u32>())
}

#[unsafe(no_mangle)]
pub fn pointer_from(view: Maybe, ptr: NonNull<u32>) -> Maybe {
    view.map(|p| p.with_addr(ptr.addr()))
}

#[unsafe(no_mangle)]
pub fn select(view: Maybe, keep: bool) -> Maybe {
    if keep { view } else { None }
}

#[unsafe(no_mangle)]
pub fn if_present(view: Maybe, out: &mut usize) {
    if let Some(p) = view {
        *out = p.addr().get() ^ p.len();
    }
}

#[unsafe(no_mangle)]
pub fn split(a: u32, b: u32, c: u32, view: Maybe) -> usize {
    view.map_or(a as usize, |s| s.len() ^ b as usize ^ c as usize)
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn or_none(p: NonNull<u16>, n: usize) -> Option<NonNull<[u16]>> {
    if n == 0 { None } else { Some(NonNull::slice_from_raw_parts(p, n)) }
}

#[unsafe(no_mangle)]
pub fn linked(p: NonNull<u16>, n: usize) -> usize {
    or_none(p, n).map_or(123, |x| x.len())
}
