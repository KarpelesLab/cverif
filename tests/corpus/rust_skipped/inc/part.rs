// Items of the including module, and a macro for what follows there.
#[unsafe(no_mangle)]
pub extern "C" fn part(x: u32) -> u32 {
    x.wrapping_mul(7)
}

macro_rules! scaled {
    ($e:expr) => {
        $e.wrapping_mul(3)
    };
}
