#[unsafe(no_mangle)]
pub extern "C" fn deep(x: u32) -> u32 {
    x.rotate_left(9)
}
