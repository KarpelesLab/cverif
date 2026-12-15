#![no_std]
#![no_main]

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

#[repr(C, packed)]
pub struct Four(pub u8, pub u32);
#[repr(C, packed)]
pub struct Eight(pub u8, pub u64);

#[unsafe(no_mangle)]
pub fn read4(x: &Four) -> u32 {
    x.1
}

#[unsafe(no_mangle)]
pub fn read8(x: &Eight) -> u64 {
    x.1
}

#[unsafe(no_mangle)]
pub fn write4(x: &mut Four, v: u32) {
    x.1 = v
}

#[unsafe(no_mangle)]
pub fn write8(x: &mut Eight, v: u64) {
    x.1 = v
}
