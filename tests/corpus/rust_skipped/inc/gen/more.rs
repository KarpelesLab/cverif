// An included file names its own includes from where it is.
include!("deep.rs");

pub fn more(x: u32) -> u32 {
    deep(x) ^ 0x10
}
