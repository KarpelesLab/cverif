#![no_std]
extern crate core as std;

use std::str;

mod char {
    pub const MAX:u32 = 17;
}
mod u32 {
    pub const MAX:u32 = 20;
}

#[unsafe(no_mangle)]
pub fn custom(x:char) -> u32 {
    (x as u32) ^ char::MAX ^ u32::MAX
}

#[unsafe(no_mangle)]
pub fn length(x:&str) -> usize {
    x.len()
}

mod child {
    #[unsafe(no_mangle)]
    pub fn original(x:u32) -> u32 { x ^ u32::MAX }
}
