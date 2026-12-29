//! A macro that stays in a function and whose definition writes built-in
//! attributes. A transcription copies the tokens of the definition in
//! order, so the `#` of each stands before the same bracket in every
//! expansion, and the name in it is one no macro can have.
#![no_std]

pub struct Guard(pub *mut u32);

macro_rules! kind {
    ($t:ty) => {{
        #[inline(always)]
        fn one() -> u32 {
            1
        }
        #[allow(unused_variables)]
        let unused = 0u32;
        #[cfg(target_pointer_width = "32")]
        #[doc = "the value of the first arm"]
        #[must_use]
        #[cold]
        #[allow(dead_code)]
        #[deprecated]
        fn two() -> u32 {
            2
        }
        one()
    }};
    ($($t:tt)*) => {
        2u32
    };
}

// No function of the crate implements Drop for `Guard`, and the macro
// that stays could not: letting one go stores nothing.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn held(p: *mut u32, x: u32) -> u32 {
    let _guard = Guard(p);
    x.wrapping_add(1)
}

// Which arm rustc takes here is not decided, and the invocation stays.
#[unsafe(no_mangle)]
pub extern "C" fn undecided(x: u32) -> u32 {
    x ^ kind!(u32 + Send)
}
