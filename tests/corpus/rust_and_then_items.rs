#![no_std]

#[repr(C)]
pub struct Queue {
    byte: u8,
}

impl Queue {
    fn peek(&self) -> Option<u8> {
        if self.byte == 0 { None } else { Some(self.byte ^ 3) }
    }

    fn pull(&mut self) -> Option<u8> {
        let old = self.byte;
        self.byte = old.wrapping_add(1);
        Some(old)
    }
}

fn translate(q: &Queue) -> Option<u8> {
    Some(q.byte ^ 7)
}

#[unsafe(no_mangle)]
pub fn peek(q: Option<&Queue>) -> u8 {
    q.and_then(Queue::peek).unwrap_or(13)
}

#[unsafe(no_mangle)]
pub fn pull(q: Option<&mut Queue>) -> u8 {
    q.and_then(Queue::pull).unwrap_or(17)
}

#[unsafe(no_mangle)]
pub fn read(q: Option<&Queue>) -> u8 {
    q.and_then(translate).unwrap_or(19)
}
