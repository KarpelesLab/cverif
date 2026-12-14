#![no_std]
use core::arch::asm as thumb;

#[unsafe(no_mangle)]
pub fn asm_add(a: u32, b: u32) -> u32 {
    let sum: u32;
    unsafe {
        core::arch::asm!("add {0}, {1}, {2}",
            out(reg) sum, in(reg) a, in(reg) b,
            options(nomem, nostack, pure, preserves_flags));
    }
    sum
}

#[unsafe(no_mangle)]
pub fn asm_named(a: u32, b: u32) -> u32 {
    let x: u32;
    unsafe {
        thumb!("eor {out}, {left}, {right}",
            left = in(reg) a, right = in(reg) b, out = lateout(reg) x,
            options(pure, nomem, nostack));
    }
    x
}

#[unsafe(no_mangle)]
pub fn asm_swap(mut word: u32) -> u32 {
    unsafe { thumb!("rev {0}, {0}", inout(reg) word, options(nomem, pure, nostack)) }
    word
}

#[unsafe(no_mangle)]
pub fn asm_fixed(mut x: u32) -> u32 {
    unsafe { thumb!("rev16 r1, r1", inout("r1") x, options(nomem, nostack, preserves_flags)) }
    x
}

#[unsafe(no_mangle)]
pub fn asm_reverse(a: u32) -> u32 {
    let y: u32;
    unsafe { thumb!("rbit {}, {}", lateout(reg) y, in(reg) a, options(pure, nomem)) }
    y
}

#[unsafe(no_mangle)]
pub fn asm_split(x: u32) -> u32 {
    let y: u32;
    unsafe { thumb!("clz {0}, {0}", inlateout(reg) x => y, options(pure, nomem, nostack)) }
    y ^ x
}

#[unsafe(no_mangle)]
pub fn asm_immediate(mut value: u32) -> u32 {
    unsafe {
        thumb!("ror {value}, {value}, #{bits}", value = inout(reg) value, bits = const 7,
            options(nomem, nostack, pure, preserves_flags));
    }
    value
}

#[unsafe(no_mangle)]
pub fn asm_steps(word: u32) -> u32 {
    let x: u32;
    unsafe {
        thumb!("rev {out}, {input}", "eor {out}, {out}, {input}",
            out = out(reg) x, input = in(reg) word, options(nomem, pure, nostack));
    }
    x
}

#[unsafe(no_mangle)]
pub fn asm_scratch(mut x: u32) -> u32 {
    unsafe {
        thumb!("rev r3, {0}", "add {0}, {0}, r3",
            inout(reg) x, out("r3") _, options(nomem, nostack, pure));
    }
    x
}

#[unsafe(no_mangle)]
pub fn asm_nop(x: u32) -> u32 {
    unsafe { thumb!("nop", options(nomem, nostack)) }
    x
}

#[unsafe(no_mangle)]
pub fn asm_barrier() {
    unsafe { thumb!("dmb sy", options(nostack, preserves_flags)) }
}

#[unsafe(no_mangle)]
pub fn asm_system_read() -> u32 {
    let x: u32;
    unsafe { thumb!("mrs {}, IPSR", out(reg) x, options(nomem, nostack, preserves_flags)) }
    x
}
