#![no_std]
extern crate alloc;
use alloc::collections::VecDeque;

pub struct Queue {
    items: VecDeque<u8>,
}
pub struct Words {
    items: VecDeque<u32>,
}

#[unsafe(no_mangle)]
pub fn capacity(q: &Queue) -> usize {
    q.items.capacity()
}

#[unsafe(no_mangle)]
pub fn first(q: &Queue) -> u8 {
    q.items.front().copied().unwrap_or(7)
}

#[unsafe(no_mangle)]
pub fn last(q: &Queue) -> u8 {
    q.items.back().copied().unwrap_or(8)
}

#[unsafe(no_mangle)]
pub fn indexed(q: &Words, i: usize) -> u32 {
    q.items.get(i).copied().unwrap_or(9)
}

#[unsafe(no_mangle)]
pub fn counted(q: &Queue, i: &mut usize) -> u8 {
    q.items
        .get({
            *i = i.wrapping_add(1);
            *i
        })
        .copied()
        .unwrap_or(10)
}

#[unsafe(no_mangle)]
pub fn change_first(q: &mut Queue) {
    if let Some(x) = q.items.front_mut() {
        *x = 11;
    }
}

#[unsafe(no_mangle)]
pub fn change_last(q: &mut Queue) {
    if let Some(x) = q.items.back_mut() {
        *x = 12;
    }
}

#[unsafe(no_mangle)]
pub fn change_at(q: &mut Words, i: usize) {
    if let Some(x) = q.items.get_mut(i) {
        *x = 13;
    }
}

#[unsafe(no_mangle)]
pub fn take_first(q: &mut Queue) -> u8 {
    q.items.pop_front().unwrap_or(14)
}

#[unsafe(no_mangle)]
pub fn take_last(q: &mut Words) -> u32 {
    q.items.pop_back().unwrap_or(15)
}
