#![no_std]

#[repr(transparent)]
pub struct Word(pub u32);

#[repr(transparent)]
pub struct Projection(pub u32);

pub trait Read {
    fn project(&self) -> u32;
}

impl Read for Word {
    fn project(&self) -> u32 {
        self.0.wrapping_add(3)
    }
}

macro_rules! fields {
    () => {
        #[doc(hidden)]
        #[allow(dead_code)]
        pub(crate) struct Projection<'a> {
            value: &'a u32,
        }
    };
}

macro_rules! method {
    () => {
        #[doc(hidden)]
        #[inline]
        pub(crate) fn project(&self) -> u32 {
            let projected = Projection { value: &self.0 };
            projected.value.wrapping_add(7)
        }
    };
}

macro_rules! checks {
    () => {
        struct Origin<T> {
            field: T,
        }
        impl core::marker::Unpin for Word where Origin<u32>: Unpin {}
        trait WithoutDrop {}
        #[allow(drop_bounds)]
        impl<T: core::ops::Drop> WithoutDrop for T {}
        impl WithoutDrop for Word {}
    };
}

// The macros can emit multiple items, or a single method inside an impl.
// Their helper declarations stay local to this constant.
const _: () = {
    fields! {}
    impl Word {
        method! {}
    }
    checks! {}
    #[allow(dead_code)]
    fn check_alignment(word: &Word) {
        let _ = &word.0;
    }
};

#[unsafe(no_mangle)]
pub extern "C" fn adjusted(x: u32) -> u32 {
    Projection(x).0.wrapping_add(1)
}

#[unsafe(no_mangle)]
pub extern "C" fn projected(x: u32) -> u32 {
    Word(x).project()
}
