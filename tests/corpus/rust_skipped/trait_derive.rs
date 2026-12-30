#![no_std]

pub trait Hash {
    fn value(&self) -> u32;
}

mod aliases {
    pub type Eq = u32;
}

mod inner {
    use crate::aliases::*;
    use crate::Hash;

    #[repr(transparent)]
    #[derive(Copy, ::core::clone::Clone, PartialEq, Eq, Hash)]
    struct Id(Eq);

    impl Hash for Id {
        fn value(&self) -> u32 {
            self.0.wrapping_add(7)
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn shifted(x: u32) -> u32 {
        Id(x).value()
    }
}
