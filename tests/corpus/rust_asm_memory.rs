#![no_std]
use core::arch::asm;

#[unsafe(no_mangle)]
pub unsafe fn asm_load_word(ptr: *const u32) -> u32 {
    let word: u32;
    unsafe {
        asm!("ldr {word}, [{ptr}, #{offset}]",
            ptr = in(reg) ptr, word = lateout(reg) word, offset = const 4,
            options(pure, readonly, nostack, preserves_flags));
    }
    word
}

#[unsafe(no_mangle)]
pub unsafe fn asm_signed_byte(ptr: *const i8, index: usize) -> i32 {
    let value: i32;
    unsafe {
        asm!("ldrsb {0}, [{1}, {2}]", lateout(reg) value, in(reg) ptr, in(reg) index,
            options(readonly, nostack, preserves_flags));
    }
    value
}

#[unsafe(no_mangle)]
pub unsafe fn asm_write_half(ptr: *mut u16, value: u32) {
    unsafe {
        asm!("strh r1, [r0]", in("r0") ptr, in("r1") value, options(nostack, preserves_flags));
    }
}

#[unsafe(no_mangle)]
pub unsafe fn asm_toggle_byte(ptr: *mut u8, mask: u32) -> u32 {
    let value: u32;
    unsafe {
        asm!("ldrb {0}, [{1}]", "eor {0}, {0}, {2}", "strb {0}, [{1}]",
            out(reg) value, in(reg) ptr, in(reg) mask, options(nostack, preserves_flags));
    }
    value
}

#[unsafe(no_mangle)]
pub unsafe fn asm_copy_word(dst: *mut u32, src: *const u32, idx: usize) {
    unsafe {
        asm!("ldr {0}, [{1}, {2}, lsl #2]", "str {0}, [{3}]",
            out(reg) _, in(reg) src, in(reg) idx, in(reg) dst, options(nostack, preserves_flags));
    }
}

#[unsafe(no_mangle)]
pub unsafe fn asm_halfword_after_store(ptr: *mut u16, x: u32) -> u32 {
    let value: u32;
    unsafe {
        ptr.write(x as u16);
        asm!("ldrh {}, [{}]", lateout(reg) value, in(reg) ptr, options(readonly, nostack));
    }
    value
}

#[unsafe(no_mangle)]
pub unsafe fn asm_read_back(ptr: *mut u32, x: u32) -> u32 {
    unsafe {
        asm!("str {}, [{}]", in(reg) x, in(reg) ptr, options(nostack, preserves_flags));
        ptr.read()
    }
}

#[unsafe(no_mangle)]
pub fn asm_next_word(mut ptr: *const u32) -> *const u32 {
    unsafe {
        asm!("add {0}, {0}, #4", inout(reg) ptr, options(pure, nomem, nostack));
    }
    ptr
}
