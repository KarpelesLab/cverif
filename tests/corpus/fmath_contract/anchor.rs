//! A Rust static library with nothing of its own to say: linked with a C caller, it brings
//! `compiler_builtins`, whose `fmaxf`, `fminf`, `fmax` and `fmin` are weak symbols the link
//! takes for the C program's calls (issue #275).
#![no_std]

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_anchor(a: u32) -> u32 {
    a.wrapping_add(1)
}
