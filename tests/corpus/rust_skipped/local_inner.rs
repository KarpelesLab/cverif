#![no_std]

// A name the macro writes itself is looked up at the root of the crate.
#[macro_export(local_inner_macros)]
macro_rules! op {
    ($a:expr, $b:expr) => {
        add_one!($a).wrapping_add($b)
    };
}

// A name the user gave is looked up where the macro is used.
#[macro_export(local_inner_macros)]
macro_rules! via {
    ($m:ident, $a:expr) => {
        $m!($a)
    };
}

// The name keeps its root when another macro makes the invocation of it.
#[macro_export(local_inner_macros)]
macro_rules! forward {
    ($a:expr) => {
        call!(add_one, $a)
    };
}

// The tokens stay the ones written: a name, `!` and a group, no path.
#[macro_export(local_inner_macros)]
macro_rules! halves {
    ($a:expr) => {
        pieces!(add_one!($a))
    };
}

// A keyword before `!` invokes nothing, and a name in the group after
// it is one the macro wrote like any other.
#[macro_export(local_inner_macros)]
macro_rules! unless_zero {
    ($a:expr) => {
        if !(add_one!($a) == 1) { add_one!($a) } else { 0 }
    };
}

#[macro_export]
macro_rules! call {
    ($n:ident, $a:expr) => {
        $n!($a)
    };
}

#[macro_export]
macro_rules! pieces {
    ($n:ident ! $args:tt) => {
        $n! $args
    };
    ($($t:tt)*) => {
        0u32
    };
}

#[macro_export]
macro_rules! add_one {
    ($a:expr) => {
        $a.wrapping_add(1)
    };
}

pub mod inner {
    // In scope where the macros are used, and not the macro they name.
    macro_rules! add_one {
        ($a:expr) => {
            $a.wrapping_add(100)
        };
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn rooted(x: u32, y: u32) -> u32 {
        op!(x, y)
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn captured(x: u32) -> u32 {
        via!(add_one, x)
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn forwarded(x: u32) -> u32 {
        forward!(x)
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn split(x: u32) -> u32 {
        halves!(x)
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn unless(x: u32) -> u32 {
        unless_zero!(x)
    }
}

// An attribute for the formatter leaves the definition as it is written.
#[rustfmt::skip]
macro_rules! table {
    ($name:ident $v:expr) => { pub const $name: u32 = $v; };
}

table!(STEP 7);

#[unsafe(no_mangle)]
pub extern "C" fn stepped(x: u32) -> u32 {
    x.wrapping_add(STEP)
}
