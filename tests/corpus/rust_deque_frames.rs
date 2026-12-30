#![no_std]
extern crate alloc;
use alloc::collections::VecDeque;

type Frame = [u8; 3];
pub struct Frames {
    entries: VecDeque<Frame>,
}

impl Frames {
    fn head(&self) -> Option<Frame> {
        self.entries.front().copied()
    }

    fn next(&mut self) -> Option<Frame> {
        self.entries.pop_front()
    }
}

#[unsafe(no_mangle)]
pub fn read_frame(q: Option<&Frames>) -> Option<Frame> {
    q.and_then(Frames::head)
}

#[unsafe(no_mangle)]
pub fn take_frame(q: Option<&mut Frames>) -> Option<Frame> {
    q.and_then(Frames::next)
}
