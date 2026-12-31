#![no_std]
extern crate alloc;
use alloc::collections::VecDeque;

pub struct Bytes {
    items: VecDeque<u8>,
}

pub struct Words {
    items: VecDeque<u32>,
}

pub struct Frames {
    items: VecDeque<[u8; 3]>,
}

#[repr(C)]
pub struct Handle {
    _private: [u8; 0],
}

#[unsafe(no_mangle)]
pub unsafe fn try_back(q: *mut Handle, v: u8) -> bool {
    if q.is_null() {
        return false;
    }
    let q = unsafe { &mut *q.cast::<Bytes>() };
    if q.items.len() >= q.items.capacity() {
        return false;
    }
    q.items.push_back(v);
    true
}

#[unsafe(no_mangle)]
pub fn try_front(q: &mut Words, v: u32) {
    if q.items.len() < q.items.capacity() {
        q.items.push_front(v);
    }
}

impl Frames {
    fn append(&mut self, v: &[u8; 3]) {
        if self.items.len() < self.items.capacity() {
            self.items.push_back(*v);
        }
    }
}

#[unsafe(no_mangle)]
pub fn try_append(q: &mut Frames, v: &[u8; 3]) {
    q.append(v);
}

#[unsafe(no_mangle)]
pub fn try_frame(q: &mut Frames, v: &[u8; 3]) {
    if q.items.len() < q.items.capacity() {
        q.items.push_front(*v);
    }
}

#[unsafe(no_mangle)]
pub fn mark_first(q: &mut Words, v: u32) -> u32 {
    if q.items.len() >= q.items.capacity() {
        return 0;
    }
    let slot = q.items.push_front_mut(v);
    *slot |= 0x10;
    *slot
}

#[unsafe(no_mangle)]
pub fn enqueue_frame(q: &mut Frames, data: u8, kind: u8) {
    if q.items.len() < q.items.capacity() {
        let slot = q.items.push_back_mut([kind, 0, 0]);
        slot[2] = data;
    }
}

#[unsafe(no_mangle)]
pub fn tail_slot(q: &mut Bytes, v: u8) -> *mut u8 {
    if q.items.len() >= q.items.capacity() {
        return core::ptr::null_mut::<u8>();
    }
    q.items.push_back_mut(v) as *mut u8
}
