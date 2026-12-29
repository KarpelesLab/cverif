//! `into_iter()` on an array gives its elements from Rust 2021 on. Before,
//! the method call does not see `IntoIterator` of the array, borrows it and
//! gives references. An element here is one byte, a reference four.
#![no_std]

#[inline(always)]
fn width<T>(_item: T) -> usize {
    core::mem::size_of::<T>()
}

#[unsafe(no_mangle)]
pub fn widths(a: [u8; 3]) -> usize {
    let mut total = 0;
    for item in a.into_iter() {
        total += width(item);
    }
    total
}

/// The method of an integer is the same on an element and on a reference
/// to it: both readings are this function.
#[unsafe(no_mangle)]
pub fn rotated(a: [u32; 3], count: &mut u32) -> u32 {
    let mut total = 0u32;
    for item in a.into_iter() {
        *count = count.wrapping_add(1);
        total = total.wrapping_add(item.rotate_left(1));
    }
    total
}
