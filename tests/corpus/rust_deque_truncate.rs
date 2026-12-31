#![no_std]
extern crate alloc;
use alloc::collections::VecDeque;

pub struct Bytes {
    items: VecDeque<u8>,
}

pub struct Frames {
    items: VecDeque<[u8; 64]>,
}

#[unsafe(no_mangle)]
pub fn keep_prefix(q: &mut Bytes, n: usize) -> usize {
    q.items.truncate(n);
    q.items.len()
}

#[unsafe(no_mangle)]
pub fn drop_last(q: &mut Frames) {
    q.items.truncate(q.items.len().saturating_sub(1));
}

#[unsafe(no_mangle)]
pub fn remove_frames(q: &mut Frames) {
    q.items.truncate(0);
}

#[unsafe(no_mangle)]
pub fn reset_frames(q: &mut Frames) {
    q.items.clear();
}
