#![no_std]
use core::arch::{asm, naked_asm};

#[unsafe(no_mangle)]
pub unsafe fn read_pair(ptr: *const u32) -> u32 {
    let a: u32;
    let b: u32;
    unsafe {
        asm!("ldrd {0}, {1}, [{2}, #8]", lateout(reg) a, lateout(reg) b, in(reg) ptr,
            options(readonly, nostack, preserves_flags));
    }
    a.wrapping_sub(b)
}

#[unsafe(no_mangle)]
pub unsafe fn store_pair(ptr: *mut u32, a: u32, b: u32) {
    unsafe {
        asm!("strd r1, r2, [r0]", in("r0") ptr, in("r1") a, in("r2") b, options(nostack));
    }
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn copy_pair(_: *mut u32, _: *const u32) {
    naked_asm!("ldrd r2, r3, [r1]", "strd r2, r3, [r0]", "bx lr")
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
pub extern "C" fn table(_: u32) -> u32 {
    naked_asm!(
        "cmp r0, #1",
        "bhi 4f",
        "tbb [pc, r0]",
        "2: .byte (3f - 2b)/2, (4f - 2b)/2",
        "3: movs r0, #9",
        "bx lr",
        "4: movs r0, #7",
        "bx lr"
    )
}
