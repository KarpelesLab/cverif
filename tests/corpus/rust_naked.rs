#![no_std]

use core::arch::naked_asm as thumb;

#[unsafe(naked)]
#[unsafe(no_mangle)]
pub extern "C" fn reverse_word(_: u32) -> u32 {
    core::arch::naked_asm!("rev r0, r0", "bx lr")
}

const ADDEND: u32 = 5;

#[unsafe(export_name = "adjust")]
#[unsafe(naked)]
pub unsafe extern "C" fn adjusted(_: u32) -> u32 {
    thumb!("adds r0, #{amount}", "bx lr", amount = const ADDEND + 2,);
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
pub extern "C" fn absolute(_: i32) -> i32 {
    thumb!(
        "cmp r0, #0",
        "bge 2f",
        "rsbs r0, r0, #0",
        "2: bx lr"
    )
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
pub extern "C" fn save_regs(_: u32) -> u32 {
    thumb!("push {{r4, lr}}", "mov r4, r0", "eors r0, r4", "pop {{r4, pc}}")
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
pub extern "C" fn save_raw(_: u32) -> u32 {
    thumb!(r#"
        push {r4, lr}
        mov r4, r0
        adds r0, r4
        pop {r4, pc}
    "#, options(raw));
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
pub extern "C" fn jump_adjust(_: u32) -> u32 {
    thumb!("b {go}", go = sym adjusted)
}
