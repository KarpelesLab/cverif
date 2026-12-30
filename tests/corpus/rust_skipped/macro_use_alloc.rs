#![no_std]

pub mod early {
    use alloc::{vec, vec::Vec};

    // The import below is in scope in the whole crate, also before it.
    #[unsafe(no_mangle)]
    pub extern "C" fn count(x: u32) -> usize {
        let v: Vec<u32> = vec![x, 2];
        v.len()
    }
}

#[macro_use]
extern crate alloc;

#[unsafe(no_mangle)]
pub extern "C" fn text(x: u32) -> usize {
    format!("{x}").len()
}

#[unsafe(no_mangle)]
pub extern "C" fn scale(x: u32) -> u32 {
    assert!(x < 5 || x > 2);
    x.wrapping_mul(3)
}

// A definition in the textual scope comes before the imported `vec!`.
macro_rules! vec {
    ($a:expr, $b:expr) => {
        $a.wrapping_add($b)
    };
}

#[unsafe(no_mangle)]
pub extern "C" fn local(x: u32) -> u32 {
    vec![x, 7]
}

// A glob in one method has no effect on a macro of another method.
pub struct Label;

impl Label {
    pub fn value() -> usize {
        use core::usize::*;
        MAX
    }

    pub fn formatted_length(x: u32) -> usize {
        format!("value={x}").len()
    }
}
