#![no_std]

macro_rules! logging {
    ($($body:tt)*) => {
        #[cfg(feature = "logging")]
        { $($body)* }
    }
}

macro_rules! trace {
    ($v:ident) => {
        logging!($v = $v.wrapping_add(3))
    };
}

#[unsafe(no_mangle)]
pub fn step(mut x: u32) -> u32 {
    if x > 5 {
        trace!(x);
    } else {
        x = x.wrapping_add(1);
        trace!(x);
    }
    x
}
