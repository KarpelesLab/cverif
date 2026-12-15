#![no_std]
#![no_main]

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

#[unsafe(no_mangle)]
pub fn copy(src: &[u8], dst: &mut [u8]) {
    if src.len() == dst.len() {
        dst.copy_from_slice(src);
    }
}
