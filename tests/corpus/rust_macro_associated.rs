#![no_std]
macro_rules! declaration {
    () => {
        fn width(&self) -> u32;
    };
}
macro_rules! implementation {
    () => {
        #[inline(always)]
        fn width(&self) -> u32 {
            self.0.wrapping_add(7)
        }
    };
}
unsafe trait Screen {
    #[cfg(any())]
    missing!();
    declaration!();
}
#[repr(transparent)]
struct Panel(u32);
unsafe impl Screen for Panel {
    #[cfg(any())]
    missing!();
    implementation!();
}
#[unsafe(no_mangle)]
pub extern "C" fn f(n: u32) -> u32 {
    Panel(n).width()
}
