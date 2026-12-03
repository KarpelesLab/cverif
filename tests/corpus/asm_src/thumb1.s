@ The same for a processor with 16-bit Thumb only (ARMv6-M).
        .syntax unified
        .cpu cortex-m0plus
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
        mov     r1, r8
        str     r1, [r0, #28]
        mov     r1, r9
        str     r1, [r0, #32]
        mov     r1, r10
        str     r1, [r0, #36]
        mov     r1, r11
        str     r1, [r0, #40]
        mov     r1, r13
        str     r1, [r0, #44]
        mov     r1, lr
        str     r1, [r0, #8]
        ldr     r1, tail_addr
        bx      r1
        .align  2
tail_addr:
        .word   save_tail
        .size save_ctx, .-save_ctx

        .global sum_bytes
        .type sum_bytes, %function
        .thumb_func
sum_bytes:
        movs    r2, #0
        cmp     r1, #0
        beq     2f
1:      ldrb    r3, [r0]
        adds    r0, #1
        adds    r2, r2, r3
        subs    r1, #1
        bne     1b
2:      mov     r0, r2
        bx      lr
        .size sum_bytes, .-sum_bytes

        .global startup
        .type startup, %function
        .thumb_func
startup:
        ldr     r0, =stack_top
        mov     sp, r0
        bl      helper
hang:   b       hang
        .ltorg
        .size startup, .-startup
