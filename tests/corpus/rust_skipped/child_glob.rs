#![no_std]

// With a macro in the crate, an import that names an item of a module
// with glob imports could be the import of a macro that a glob brings
// there.
#[macro_export]
macro_rules! double {
    ($e:expr) => {
        $e.wrapping_mul(2)
    };
}

// The parent names items of its child, and the child reads the names of
// the parent through a glob. No macro has these names.
pub mod outer {
    pub use self::inner::Step;
    pub use self::inner::apply;

    #[inline(always)]
    pub fn base() -> u32 {
        3
    }

    #[inline(always)]
    pub fn scale() -> u32 {
        5
    }

    mod inner {
        use super::*;

        #[repr(transparent)]
        pub struct Step(pub u32);

        // The child's own function comes before the one of the glob.
        #[inline(always)]
        fn scale() -> u32 {
            7
        }

        #[inline(always)]
        pub fn apply(x: u32) -> Step {
            Step(x.wrapping_add(base()).wrapping_mul(scale()))
        }
    }
}

// Here the name is a macro's: the child brings it in with its glob of the
// crate root, and the parent gives it another name.
pub mod tools {
    pub use self::all::double as twice;

    mod all {
        pub use crate::*;
    }
}

// A name that only an import gives to a macro is a macro's name as well.
// This import brings no function: the one of that name comes from the
// glob next to it.
pub mod chain {
    pub use self::link::twice as thrice;
    pub use super::plain::*;

    mod link {
        pub use crate::tools::*;
    }
}

pub mod plain {
    #[inline(always)]
    pub fn thrice(x: u32) -> u32 {
        x.wrapping_mul(3)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn stepped(x: u32) -> u32 {
    let outer::Step(value) = outer::apply(crate::double!(x));
    value
}

#[unsafe(no_mangle)]
pub extern "C" fn twiced(x: u32) -> u32 {
    tools::twice!(x) ^ outer::scale()
}

#[unsafe(no_mangle)]
pub extern "C" fn chained(x: u32) -> u32 {
    chain::thrice(chain::thrice!(x))
}
