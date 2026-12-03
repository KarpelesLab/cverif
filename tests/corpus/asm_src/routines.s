@ Routines written in assembly, for the assembly front end (tests/asm_src.rs).
        .syntax unified
        .cpu cortex-m3
        .thumb
        .text

        .global save_ctx
        .type save_ctx, %function
        .thumb_func
save_ctx:
        str     r4, [r0, #12]
        str     r5, [r0, #16]
        str     r6, [r0, #20]
        str     r7, [r0, #24]
        str     r8, [r0, #28]
        str     r9, [r0, #32]
        str     r10, [r0, #36]
        str     r11, [r0, #40]
        str     r13, [r0, #44]
        str     lr, [r0, #8]
        b       save_tail
        .size save_ctx, .-save_ctx

        .global load_consts
        .type load_consts, %function
        .thumb_func
load_consts:
        ldr     r0, =0x12345678
        ldr     r1, =table
        ldr     r2, =ext_var+4
        ldr     r3, [r1]
        adds    r0, r0, r3
        ldr     r3, =save_ctx
        bx      lr
        .ltorg
        .size load_consts, .-load_consts
        .align 2
table:  .word   1, 2, 0xdeadbeef
        .short  7
        .byte   1, 2
        .asciz  "hi"
        .align  2

        .global sum_bytes
        .type sum_bytes, %function
        .thumb_func
sum_bytes:
        movs    r2, #0
        cbz     r1, 2f
1:      ldrb    r3, [r0], #1
        add     r2, r3
        subs    r1, #1
        bne     1b
2:      mov     r0, r2
        bx      lr
        .size sum_bytes, .-sum_bytes

        .global mixed
        .type mixed, %function
        .thumb_func
mixed:
        push    {r4-r7, lr}
        sub     sp, #12
        add     r7, sp, #4
        mov     r4, r0
        lsls    r5, r1, #2
        lsr     r6, r4, r5
        mul     r0, r4, r5
        and     r0, r0, #0xff
        orr     r0, r0, r4, lsl #3
        mvns    r1, r0
        cmp     r0, #10
        it      lt
        movlt   r0, #10
        ite     eq
        moveq   r1, #1
        movne   r1, #2
        uxtb    r0, r0
        sxth    r1, r1
        rev     r2, r2
        clz     r3, r3
        udiv    r0, r0, r1
        mls     r0, r1, r2, r3
        str     r0, [sp, #4]
        ldr     r1, [sp, #4]
        strb    r0, [r7, #1]!
        ldrh    r2, [r4, r5, lsl #1]
        ldrsb   r2, [r4, #3]
        bl      helper
        blx     r4
        tst     r0, r1
        beq     3f
        rsbs    r0, r0, #0
3:      add     sp, #12
        pop     {r4-r7, pc}
        .size mixed, .-mixed

        .global system
        .type system, %function
        .thumb_func
system:
        cpsid   i
        mrs     r0, primask
        msr     basepri, r0
        wfi
        svc     3
        bkpt    1
        dsb
        isb
        nop
        cpsie   i
        bx      lr
        .size system, .-system

        .global startup
        .type startup, %function
        .thumb_func
startup:
        ldr     sp, =stack_top
        adr     r0, message
        bl      helper
hang:   b       hang
        .align  2
message:
        .ascii  "up\n"
        .byte   0
        .ltorg
        .size startup, .-startup
