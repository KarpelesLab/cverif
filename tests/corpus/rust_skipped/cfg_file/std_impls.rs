use super::*;

#[derive(Clone, Copy)]
pub struct Sample(pub u32);

pub fn double(s: Sample) -> u32 {
    assert!(s.0 < 0x8000_0000);
    s.0.wrapping_mul(2)
}

pub fn guard(p: *mut u32) -> Guard {
    Guard(p)
}
