@ Bare-metal harness for tests/qemu_diff.rs: vector table, case entry and the exception
@ handler that ends every case.  Thumb-1 only, so that the same source runs on ARMv6-M.
@
@ A case runs in Thread mode on the process stack.  It ends with an exception (the UDF that
@ fills the code field, the UDF at the return pad its LR points to, or a fault of its own);
@ the handler stores the registers and fault status in `out_regs` and returns to
@ `case_resume`, which resumes the C loop that called `run_case`.

    .syntax unified
    .thumb

    .section .vectors, "a"
    .global vectors
vectors:
    .word   RAM_BASE + 0x4000       @ main stack (handlers)
    .word   reset + 1
    .rept   46
    .word   fault_handler + 1
    .endr

    .text

    .thumb_func
reset:
    ldr     r0, =__bss_start
    ldr     r1, =__bss_end
    movs    r2, #0
1:  cmp     r0, r1
    bhs     2f
    str     r2, [r0]
    adds    r0, #4
    b       1b
2:
#ifdef HAS_FPU
    @ Enable the floating-point unit (CPACR: full access to CP10 and CP11), without automatic
    @ state preservation or lazy stacking (FPCCR = 0), so that every exception frame is the
    @ basic one the handler reads.
    ldr     r0, =0xe000ed88
    ldr     r1, [r0]
    ldr     r2, =0x00f00000
    orrs    r1, r2
    str     r1, [r0]
    ldr     r0, =0xe000ef34
    movs    r1, #0
    str     r1, [r0]
    dsb
    isb
#endif
    ldr     r0, =RAM_BASE + 0x3c00
    msr     psp, r0
    movs    r0, #2
    msr     control, r0             @ Thread mode uses the process stack
    isb
    bl      harness_main
3:  b       3b

@ void run_case(const struct case_in *c)
    .global run_case
    .thumb_func
run_case:
    push    {r4-r7, lr}
    mov     r1, r8
    mov     r2, r9
    mov     r3, r10
    mov     r4, r11
    push    {r1-r4}
    ldr     r1, =saved_sp
    mov     r2, sp
    str     r2, [r1]
#ifdef HAS_FPU
    @ s0-s31 from the first words of the data window (as the executor is told), FPSCR = 0
    ldr     r1, =RAM_BASE + 0x1000
    .inst.w 0xec910a20              @ vldmia r1, {s0-s31}
    movs    r1, #0
    .inst.w 0xeee11a10              @ vmsr fpscr, r1
#endif
    ldr     r1, [r0, #52]           @ sp: the word below it holds the entry address
    subs    r1, #4
    mov     sp, r1
    ldr     r1, [r0, #60]
#ifdef HAS_DSP
    .inst.w 0xf3818c00              @ msr APSR_nzcvqg, r1 (and the GE flags, bits 19:16)
#else
    msr     APSR_nzcvq, r1          @ nothing below changes the flags
#endif
    ldr     r1, [r0, #32]
    mov     r8, r1
    ldr     r1, [r0, #36]
    mov     r9, r1
    ldr     r1, [r0, #40]
    mov     r10, r1
    ldr     r1, [r0, #44]
    mov     r11, r1
    ldr     r1, [r0, #48]
    mov     r12, r1
    ldr     r1, [r0, #56]
    mov     lr, r1
    .hword  0xc8ff                  @ ldm r0, {r0-r7}
    pop     {pc}

    .thumb_func
case_resume:
    pop     {r1-r4}
    mov     r8, r1
    mov     r9, r2
    mov     r10, r3
    mov     r11, r4
    pop     {r4-r7, pc}

@ out_regs: r0-r12, sp, lr, pc, xpsr, cfsr, hfsr, ipsr, frame address
    .thumb_func
fault_handler:
    ldr     r0, =out_regs
    str     r4, [r0, #16]
    str     r5, [r0, #20]
    str     r6, [r0, #24]
    str     r7, [r0, #28]
    mov     r1, r8
    str     r1, [r0, #32]
    mov     r1, r9
    str     r1, [r0, #36]
    mov     r1, r10
    str     r1, [r0, #40]
    mov     r1, r11
    str     r1, [r0, #44]
    mrs     r1, psp
    str     r1, [r0, #84]
    ldr     r2, [r1, #0]
    str     r2, [r0, #0]
    ldr     r2, [r1, #4]
    str     r2, [r0, #4]
    ldr     r2, [r1, #8]
    str     r2, [r0, #8]
    ldr     r2, [r1, #12]
    str     r2, [r0, #12]
    ldr     r2, [r1, #16]
    str     r2, [r0, #48]
    ldr     r2, [r1, #20]
    str     r2, [r0, #56]
    ldr     r2, [r1, #24]
    str     r2, [r0, #60]
    ldr     r3, [r1, #28]
    str     r3, [r0, #64]
    adds    r1, #32
    lsrs    r3, r3, #10             @ xpsr bit 9: the frame was realigned
    bcc     1f
    adds    r1, #4
1:  str     r1, [r0, #52]
    mrs     r2, ipsr
    str     r2, [r0, #80]
#ifdef HAS_CFSR
    ldr     r3, =0xe000ed28
    ldr     r2, [r3]
    str     r2, [r0, #68]
    str     r2, [r3]                @ write one to clear
    ldr     r2, [r3, #4]
    str     r2, [r0, #72]
    str     r2, [r3, #4]
#endif
    @ Return to case_resume on the harness's own process stack.
    ldr     r1, =saved_sp
    ldr     r1, [r1]
    subs    r1, #32
    movs    r2, #0
    str     r2, [r1, #0]
    str     r2, [r1, #4]
    str     r2, [r1, #8]
    str     r2, [r1, #12]
    str     r2, [r1, #16]
    str     r2, [r1, #20]
    ldr     r2, =case_resume
    movs    r3, #1
    bics    r2, r3
    str     r2, [r1, #24]
    ldr     r2, =0x01000000
    str     r2, [r1, #28]
    msr     psp, r1
    bx      lr

    .pool

    .bss
    .align  2
    .global out_regs
out_regs:
    .space  4 * 24
saved_sp:
    .space  4
