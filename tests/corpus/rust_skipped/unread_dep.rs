//! A dependency for `unread.rs`, where the test asks rustc what a macro of
//! another crate does in a function body: this one implements Drop for the
//! type it is given, and the impl holds for the whole of the crate that
//! invokes it.
#![no_std]

#[macro_export]
macro_rules! attach_drop {
    ($t:ty) => {
        impl Drop for $t {
            fn drop(&mut self) {
                unsafe { *self.0 = 7 }
            }
        }
    };
}
