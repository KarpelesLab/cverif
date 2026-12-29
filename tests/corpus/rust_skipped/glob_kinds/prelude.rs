//! A glob over the prelude of a dependency, which holds only its traits
//! under names nobody writes. The module that takes it may have a trait
//! in scope, and so may the module that takes that one.
#![no_std]

pub mod prelude {
    pub use measures::prelude::*;
}

pub mod with {
    use crate::prelude::*;

    #[unsafe(no_mangle)]
    pub extern "C" fn count(a: &[u32; 4]) -> usize {
        a.len()
    }
}

pub mod without {
    #[unsafe(no_mangle)]
    pub extern "C" fn plain(a: &[u32; 4]) -> usize {
        a.len()
    }
}
