//! Modules in files of their own, each under a condition that is not
//! known. A file that is there is read to see that the module adds nothing
//! to the rest of the crate. A module whose file is not there is in no
//! crate that rustc compiles from these files.
#![no_std]

pub struct Guard(pub *mut u32);

#[cfg(feature = "std")]
mod std_impls;

// No `gone.rs` and no `gone/mod.rs`: with the feature rustc stops here.
#[cfg(feature = "gone")]
mod gone;

mod sub;

pub mod outer {
    #[cfg(feature = "inner")]
    mod inner;
}

#[cfg(feature = "named")]
#[path = "elsewhere/named.rs"]
mod named;

#[cfg(feature = "index")]
mod index;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn held(p: *mut u32, x: u32) -> u32 {
    let _guard = Guard(p);
    sub::triple(x).wrapping_add(1)
}
