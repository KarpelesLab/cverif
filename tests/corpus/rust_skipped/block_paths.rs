#![no_std]

mod first {
    macro_rules! inc { ($x:expr) => { $x.wrapping_add(1) }; }
    pub(crate) use inc;
}

mod second {
    macro_rules! inc { ($x:expr) => { $x.wrapping_add(7) }; }
    pub(crate) use inc;
}

mod functions {
    use crate::first as source;

    #[unsafe(no_mangle)]
    pub extern "C" fn add(x: u32) -> u32 {
        use crate::{second as source};
        source::inc!(x).wrapping_add(source::inc!(x))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn other(x: u32) -> u32 {
        source::inc!(x)
    }
}
