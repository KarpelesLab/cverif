#![no_std]
#![allow(unused_imports)]
extern crate core as std;

pub mod portable {
    #[doc(no_inline)]
    pub use core::hint::*;

    #[inline]
    pub fn spin_loop() {
        #[allow(deprecated)]
        core::sync::atomic::spin_loop_hint();
    }
}

#[unsafe(no_mangle)]
pub fn legacy(x: u32) -> u32 {
    portable::spin_loop();
    x.wrapping_add(1)
}

mod direct {
    use core::hint::*;

    #[unsafe(no_mangle)]
    pub fn pause(x: u32) -> u32 {
        spin_loop();
        x.rotate_left(5)
    }
}

mod forwarded {
    pub use std::hint::*;
}

mod consumer {
    use crate::forwarded::spin_loop as wait;

    #[unsafe(no_mangle)]
    pub fn renamed(x: u32) -> u32 {
        wait();
        x ^ 123
    }
}

mod local {
    use core::hint::*;

    fn spin_loop() -> u32 {
        41
    }

    #[unsafe(no_mangle)]
    pub fn overridden(x: u32) -> u32 {
        x.wrapping_add(spin_loop())
    }
}

fn own() -> u32 {
    25
}

mod named {
    use crate::own as spin_loop;
    use std::hint::*;

    #[unsafe(no_mangle)]
    pub fn explicit(x: u32) -> u32 {
        x ^ spin_loop()
    }
}

#[unsafe(no_mangle)]
pub fn block(x: u32) -> u32 {
    use core::hint::spin_loop;
    spin_loop();
    x.wrapping_sub(7)
}
