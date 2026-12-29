//! A crate that stops the build where a condition holds. The object was
//! built, so the condition did not hold where `compile_error!` stands.
#![no_std]
#![allow(unexpected_cfgs)]

#[cfg(wide)]
compile_error!("this crate has no wide build");

#[cfg(all(wide, narrow))]
#[allow(unused)]
compile_error! { "pick one of wide and narrow" }

mod inner {
    #[cfg(not(any(narrow, not(narrow))))]
    compile_error!("neither");

    pub fn step() -> u32 {
        3
    }
}

#[unsafe(no_mangle)]
pub fn stepped(x: u32) -> u32 {
    x.wrapping_add(inner::step())
}
