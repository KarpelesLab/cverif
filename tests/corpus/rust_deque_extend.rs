#![no_std]
extern crate alloc;
use alloc::collections::VecDeque;

pub struct Queue {
    items: VecDeque<u8>,
}

#[unsafe(no_mangle)]
pub fn put(q: &mut Queue, data: &[u8]) -> bool {
    if data.len() > 3 || data.len() > q.items.capacity() - q.items.len() {
        return false;
    }
    q.items.extend(data.iter().copied());
    true
}
