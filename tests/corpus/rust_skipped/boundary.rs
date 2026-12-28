#![no_std]

pub type Word = u32;

// In an expression `<`, `<<` and `|` after an operand are operators, and
// the type after `as` ends before them.
macro_rules! pick {
    ($c:expr, $a:expr, $b:expr) => {
        if $c { $a } else { $b }
    };
}

#[unsafe(no_mangle)]
pub extern "C" fn below(x: u32, y: u32) -> u32 {
    pick!(x < y, x | y, x << 2)
}

#[unsafe(no_mangle)]
pub extern "C" fn cast(x: u32, y: u32) -> u32 {
    pick!(x as u16 as u32 | 1 < y, x | y, x << 2)
}

// A type ends before `=`, and the `>` of its own arguments is part of it.
// The part after the type is optional here: taking the type for all that
// stands before the comma would leave it out.
macro_rules! constant {
    ($name:ident: $t:ty $(= $d:expr)?, $b:expr) => {
        pub const $name: u32 = 0 $(+ $d)? + $b;
    };
}

constant!(SUM: u32 = 5, 2);
constant!(LAST: Option<u32>, 1 << 4);

#[unsafe(no_mangle)]
pub extern "C" fn summed(x: u32) -> u32 {
    x.wrapping_add(SUM).wrapping_add(LAST)
}

// Types separated by `|`, the first with arguments of its own.
macro_rules! unwrap_or {
    ($name:ident($x:ident): $t:ty $(| $s:ty)* = $v:expr; $d:expr) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn $name($x: u32) -> u32 {
            let value: $t = $v;
            match value {
                Some(v) => v,
                None => $d $(+ core::mem::size_of::<$s>() as u32)*,
            }
        }
    };
}

unwrap_or!(checked(x): Option<u32> | u16 | [u8; 4] = x.checked_add(1); 9);

// A type before a group, and a path before `=`.
macro_rules! element {
    ($name:ident($x:ident): $t:ty { $v:expr } $i:expr) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn $name($x: u32) -> u32 {
            let value: $t = $v;
            value[$i]
        }
    };
}

element!(third(x): [u32; 4] { [1, x, x | 8, x << 2] } 2);

macro_rules! assign {
    ($name:ident($x:ident): $p:path = $v:expr) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn $name($x: u32) -> u32 {
            let value: $p = $v;
            value
        }
    };
}

assign!(shifted(x): crate::Word = x << 1 | 1);
