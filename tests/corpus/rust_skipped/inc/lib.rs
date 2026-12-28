#![no_std]

include!("part.rs");

pub mod inner {
    // The path starts at the directory of this file, not at `inner/`.
    include!("gen/more.rs");
}

#[unsafe(no_mangle)]
pub extern "C" fn top(x: u32) -> u32 {
    scaled!(part(x)).wrapping_add(inner::more(x))
}
