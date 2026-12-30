#![no_std]

mod table {
    use self::all::*;

    #[macro_export]
    macro_rules! entries {
        ($($name:ident => $value:expr);*) => {
            pub mod all {
                $(pub const $name: u32 = $value;)*
            }
        }
    }

    entries! { FIRST => 3; SECOND => 8 }

    pub fn first() -> u32 {
        FIRST
    }
}

mod consumer {
    use crate::table::all::*;

    #[unsafe(no_mangle)]
    pub extern "C" fn lookup() -> u32 {
        crate::table::first() + SECOND
    }
}
