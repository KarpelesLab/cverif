#![no_std]

macro_rules! emit {
    ($($i:item)*) => { $($i)* };
}
macro_rules! relay {
    ($($i:item)*) => { emit! { $($i)* } };
}

relay! {
    type Word = u32;
    const STEP: Word = 5;
    #[cfg(any())]
    compile_error!("the attribute travels with the item");
    #[unsafe(no_mangle)]
    pub extern "C" fn increment(x: Word) -> Word {
        x.wrapping_add(STEP)
    }
    mod nested {
        #[unsafe(no_mangle)]
        pub extern "C" fn nested_item(x: u32) -> u32 {
            x.rotate_right(7)
        }
    }
}

macro_rules! exports {
    ($($i:item),+) => { $(#[unsafe(no_mangle)] $i)+ };
}

exports!(
    pub extern "C" fn first(x: u32) -> u32 {
        x ^ 9
    },
    pub extern "C" fn second(x: u32) -> u32 {
        x.wrapping_mul(3)
    }
);

emit! {
    macro_rules! rotate {
        ($x:expr) => { $x.rotate_left(11) };
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn rotated(x: u32) -> u32 { rotate!(x) }
}

// An item forwarded through a token tree stays one opaque item, even
// when its first token was a visibility captured by a different macro.
macro_rules! kind {
    (fn $($rest:tt)*) => {
        1u32
    };
    ($name:ident $($rest:tt)*) => {
        2u32
    };
    ($t:ty) => {
        3u32
    };
    ($e:expr) => {
        4u32
    };
    ($i:item) => {
        5u32
    };
    ($x:tt) => {
        6u32
    };
}
macro_rules! relay_tt {
    ($x:tt) => {
        kind!($x)
    };
    ($($rest:tt)*) => {
        7u32
    };
}
macro_rules! classify {
    ($i:item) => {
        relay_tt!($i)
    };
}
macro_rules! visible {
    ($v:vis fn) => { classify!($v fn f() {}) };
}

#[unsafe(no_mangle)]
pub extern "C" fn forwarded(x: u32) -> u32 {
    let plain = classify!(
        fn f() {}
    );
    x ^ (plain | visible!(fn) << 3 | visible!(pub(crate) fn) << 6)
}

// The first arm needs a separate semicolon. The second needs the item
// itself to consume it. The item bodies and signatures are discarded.
macro_rules! boundary {
    ($i:item ; => $n:literal) => {
        $n
    };
    ($i:item => $n:literal) => {
        $n + 1u32
    };
    ($($other:tt)*) => {
        7u32
    };
}

#[unsafe(no_mangle)]
pub extern "C" fn endings(x: u32) -> u32 {
    x ^ (boundary!(fn f<T: Bound<{ 2 }>>() {}; => 2u32)
        | boundary!(const N: u32 = { 3 }; => 3u32) << 3
        | boundary!(static S: [u8; 2] = [4; 2]; => 4u32) << 6
        | boundary!(use super::{A, B}; => 5u32) << 9
        | boundary!(make! {}; => 2u32) << 12
        | boundary!(make!(); => 2u32) << 15)
}
