//! Macros of a dependency. What they write keeps the edition of this
//! crate, whatever the edition of the crate that invokes them.
#![no_std]

/// `into_iter` is written here: on an array it gives references where this
/// crate is of Rust 2018, and elements where it is of Rust 2021.
#[macro_export]
macro_rules! widths {
    ($array:expr, $width:path) => {{
        let mut total = 0;
        for item in $array.into_iter() {
            total += $width(item);
        }
        total
    }};
}

/// The path starts at the root of the invoking crate where this crate is
/// of Rust 2015, and in the invoking module where it is of Rust 2018.
#[macro_export]
macro_rules! take_size {
    () => {
        use unit::SIZE;
    };
}

#[macro_export]
macro_rules! count {
    ($a:tt) => {
        1
    };
    ($a:tt $b:tt) => {
        2
    };
}

/// `c"x"` is written here: two tokens where this crate is of Rust 2018,
/// one where it is of Rust 2021.
#[macro_export]
macro_rules! pieces {
    () => {
        $crate::count!(c"x")
    };
}

#[macro_export]
macro_rules! expression {
    ($e:expr) => { 1 };
    ($($t:tt)*) => { 2 };
}
