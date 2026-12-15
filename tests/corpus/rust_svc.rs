#![no_std]
use core::arch::asm;

#[unsafe(no_mangle)]
pub unsafe fn svc_pair(x: u32) -> u32 {
    let mut pair = [x, 7u32];
    let p = pair.as_mut_ptr();
    unsafe { asm!("svc #2", inout("r0") p => _, options(nostack)) }
    pair[1]
}

#[unsafe(no_mangle)]
pub unsafe fn svc_interior(x: u32) -> u32 {
    let mut pair = [x, 9u32];
    let p = unsafe { pair.as_mut_ptr().add(1) };
    let result: u32;
    unsafe {
        asm!("svc #{0}", const 3, inlateout("r0") x => result, in("r1") p,
             lateout("r12") _, options(nostack));
    }
    result ^ pair[0]
}
