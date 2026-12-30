#![no_std]
#![allow(deprecated, unused_imports)]
extern crate core as std;

use core::{str, usize};

#[unsafe(no_mangle)]
pub fn direct(x: usize, s: &str) -> usize {
    usize::MAX ^ x.wrapping_add(s.len())
}

mod prelude {
    pub use std::{i16, str, usize};
}

mod child {
    use crate::prelude::*;

    const HIGH: usize = usize::MAX;

    #[unsafe(no_mangle)]
    pub fn via_glob(x: usize, s: &str) -> usize {
        HIGH ^ x.rotate_right(3) ^ s.len()
    }

    #[unsafe(no_mangle)]
    pub fn signed(x: i16) -> i16 {
        i16::MIN ^ x
    }

    mod nested {
        use super::*;

        #[unsafe(no_mangle)]
        pub fn from_parent(x: usize) -> usize {
            usize::wrapping_add(x, usize::BITS as usize)
        }
    }
}

mod local {
    use crate::prelude::*;

    mod usize {
        pub const MAX: usize = 17;
    }

    #[unsafe(no_mangle)]
    pub fn local_module(x: usize) -> usize {
        usize::MAX ^ x
    }
}

#[unsafe(no_mangle)]
pub fn block(x: usize) -> usize {
    use core::usize;
    x.wrapping_sub(usize::MAX)
}

mod forwarded {
    pub use crate::prelude::usize as Word;
}

mod leaf {
    use crate::forwarded::Word as usize;

    #[unsafe(no_mangle)]
    pub fn reexported(x: usize) -> usize {
        x.wrapping_add(usize::MAX)
    }
}

mod limits {
    use core::usize::*;
    use std::isize::{MAX as HIGH, MIN as LOW};

    const OFFSET: usize = MAX ^ (LOW as usize);

    #[unsafe(no_mangle)]
    pub fn bounds(x: usize) -> usize {
        x.wrapping_add(OFFSET) ^ MIN
    }

    #[unsafe(no_mangle)]
    pub fn difference(x: isize) -> isize {
        HIGH.wrapping_sub(x)
    }

    #[unsafe(no_mangle)]
    pub fn renamed(x: u64) -> u64 {
        use core::u64 as Word;
        x ^ Word::MAX
    }
}
