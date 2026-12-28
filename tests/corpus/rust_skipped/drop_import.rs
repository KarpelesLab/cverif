#![no_std]

pub mod private {
    use core::marker::PhantomData;
    // The module hands the trait on under its own name, for the macros
    // of the crate to write `$crate::private::Drop`.
    pub use core::ops::Drop;

    #[repr(transparent)]
    pub struct Guard(pub *mut u32);

    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe { *self.0 = 7 }
        }
    }

    // `Drop` among the bounds: this is an impl of `Index`.
    pub struct Detect<T: ?Sized>(PhantomData<T>);

    #[allow(drop_bounds)]
    impl<T: ?Sized + Drop> core::ops::Index<usize> for Detect<T> {
        type Output = u32;

        fn index(&self, _: usize) -> &u32 {
            &5
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn guarded(p: *mut u32, x: u32) -> u32 {
    let _guard = private::Guard(p);
    x.wrapping_add(1)
}
