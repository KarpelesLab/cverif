#![no_std]
extern crate alloc;
use alloc::collections::VecDeque;

pub struct Bytes(VecDeque<u8>);
pub struct Reports(usize, VecDeque<[u8; 64]>);

#[unsafe(no_mangle)]
pub fn first_byte(q: &Bytes) -> u8 {
    q.0.front().copied().unwrap_or(7)
}

#[unsafe(no_mangle)]
pub fn can_accept(q: &Reports) -> bool {
    q.1.len() < q.0
}

#[unsafe(no_mangle)]
pub fn reset(q: &mut Reports) {
    q.1.clear();
}

#[unsafe(no_mangle)]
pub fn report_byte(q: &Reports) -> u8 {
    if let Some(report) = q.1.front() {
        report[0]
    } else {
        0
    }
}
