//! A module with a name twice: a public module and a private function.
//! A glob of it brings the module only, so `size_of` in the importing
//! module is the function of the prelude, and `drop` likewise.
#![no_std]
#![allow(unused)]

mod sizes {
    pub mod size_of {
        pub const WORDS: usize = 5;
    }

    fn size_of<T>() -> usize {
        99
    }

    pub fn own() -> usize {
        size_of::<u32>()
    }
}

mod user {
    use super::sizes::*;

    #[unsafe(no_mangle)]
    pub fn width(x: usize) -> usize {
        x.wrapping_add(size_of::<u32>())
    }
}

mod plain {
    pub mod count {
        pub const WORDS: usize = 5;
    }

    fn count() -> usize {
        99
    }

    pub fn own() -> usize {
        count()
    }
}

mod other {
    use super::plain::*;

    #[unsafe(no_mangle)]
    pub fn words(x: usize) -> usize {
        x.wrapping_add(count::WORDS)
    }
}
