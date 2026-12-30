#![no_std]

pub mod words {
    #[repr(transparent)]
    pub struct Word(pub u32);

    #[repr(transparent)]
    pub struct Guard(pub *mut u32);

    pub trait Read {
        fn value(&self) -> u32;
        fn bits(&self) -> u32;
    }

    // The anonymous constant gives all three impls the same condition.
    // Both methods named value are visible to the caller.
    #[cfg(target_pointer_width = "32")]
    const _: () = {
        impl Word {
            pub fn value(&self) -> u32 {
                self.0.wrapping_add(5)
            }
        }

        impl Read for Word {
            fn value(&self) -> u32 {
                self.0.wrapping_add(17)
            }

            fn bits(&self) -> u32 {
                self.0.rotate_left(3)
            }
        }

        impl Drop for Guard {
            fn drop(&mut self) {
                unsafe { *self.0 = 7 }
            }
        }
    };

    #[unsafe(no_mangle)]
    pub extern "C" fn inherent(x: u32) -> u32 {
        Word(x).value()
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn via_trait(x: u32) -> u32 {
        Word(x).bits()
    }
}

use words::Guard;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn guarded(p: *mut u32, x: u32) -> u32 {
    let _guard = Guard(p);
    x.wrapping_add(1)
}
