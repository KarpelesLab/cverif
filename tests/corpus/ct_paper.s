@ Hand-written Cortex-M3 implementations of functions of ct_paper.c (tests/ct_paper.rs): the
@ machine code Schneider et al., "Breaking Bad: How Compilers Break Constant-Time
@ Implementations" (ASIA CCS 2025), report compilers making of constant-time C, transliterated
@ to Thumb-2.  Each computes what its source does (the equivalence is proved); each leaks a
@ secret as the paper describes, except bb_mux (a predicated move, constant time on the core)
@ and dc_point_add (one branch on the declassified condition, as the source says).
    .syntax unified
    .thumb
    .cpu cortex-m3
    .text

@ Listing 2b (LLVM 15 -Os, armv7): the mask becomes a conditional move of the address to load.
    .global bb_cmovznz1
    .type bb_cmovznz1, %function
    .thumb_func
bb_cmovznz1:
    cmp r0, #0
    it ne
    movne r1, r2
    ldr r0, [r1]
    str r0, [r3]
    bx lr
    .size bb_cmovznz1, .-bb_cmovznz1

@ Listing 3b (LLVM 15 -O2, RISC-V): branch over the xor when the carried bit is 0.
    .global bb_cond_xor
    .type bb_cond_xor, %function
    .thumb_func
bb_cond_xor:
    lsrs r1, r0, #1
    lsls r0, r0, #31
    beq 1f
    eor r1, r1, #0xE1000000
1:  mov r0, r1
    bx lr
    .size bb_cond_xor, .-bb_cond_xor

@ The same xor predicated (IT): one cycle executed or not, constant time on the core.
    .global bb_mux
    .type bb_mux, %function
    .thumb_func
bb_mux:
    @ MUX(ctl & 1, x, y): x if the bit is set, else y
    lsls r0, r0, #31
    it ne
    movne r2, r1
    mov r0, r2
    bx lr
    .size bb_mux, .-bb_mux

@ Listing 4 (GCC, MIPS / i386): the carry addition is skipped when there is no carry.
    .global bb_donna128_add_hi
    .type bb_donna128_add_hi, %function
    .thumb_func
bb_donna128_add_hi:
    push {r4, r5, r6, r7}
    ldrd r4, r5, [sp, #16]
    ldrd r6, r7, [sp, #24]
    adds r2, r2, r6
    adc r3, r3, r7
    adds r0, r0, r4
    adcs r1, r1, r5
    bcc 1f
    adds r2, r2, #1
    adc r3, r3, #0
1:  mov r0, r2
    mov r1, r3
    pop {r4, r5, r6, r7}
    bx lr
    .size bb_donna128_add_hi, .-bb_donna128_add_hi

@ Section 7: a branch skips the division when the secret says its result is not used.
    .global bb_skip_div
    .type bb_skip_div, %function
    .thumb_func
bb_skip_div:
    lsls r2, r2, #31
    bne 1f
    orr r1, r1, #1
    udiv r0, r0, r1
1:  bx lr
    .size bb_skip_div, .-bb_skip_div

@ Listing 6 (LLVM 15 -Os, x86-64 cmov / aarch64 csel): the mask selects the source array.
    .global bb_ccopy_mask4
    .type bb_ccopy_mask4, %function
    .thumb_func
bb_ccopy_mask4:
    cmp r0, #0
    it ne
    movne r2, r3
    @ (one word at a time: x may overlap y or z)
    ldr r0, [r2]
    str r0, [r1]
    ldr r0, [r2, #4]
    str r0, [r1, #4]
    ldr r0, [r2, #8]
    str r0, [r1, #8]
    ldr r0, [r2, #12]
    str r0, [r1, #12]
    bx lr
    .size bb_ccopy_mask4, .-bb_ccopy_mask4

@ Listing 7 (LLVM, armv7): the conjunction of masks is tested by two branches.
    .global bb_is_nontriv_double
    .type bb_is_nontriv_double, %function
    .thumb_func
bb_is_nontriv_double:
    orrs r0, r0, r1
    bne 1f
    cbz r2, 1f
    cbz r3, 1f
    mov r0, #-1
    bx lr
1:  movs r0, #0
    bx lr
    .size bb_is_nontriv_double, .-bb_is_nontriv_double

@ One branch on the whole condition: what the source says.
    .global dc_point_add
    .type dc_point_add, %function
    .thumb_func
dc_point_add:
    orrs r0, r0, r1
    clz r0, r0
    lsrs r0, r0, #5          @ r0 = (xneq|yneq) == 0
    cmp r2, #0
    it eq
    moveq r0, #0
    cmp r3, #0
    it eq
    moveq r0, #0
    cbnz r0, 1f
    bx lr
1:  push {r4, lr}
    bl point_double
    movs r0, #1
    pop {r4, pc}
    .size dc_point_add, .-dc_point_add

@ The condition split into three branches (as the paper reports of LLVM on armv7):
@ which one is taken reveals which part of the condition failed.
    .global dc_point_add2
    .type dc_point_add2, %function
    .thumb_func
dc_point_add2:
    orrs r0, r0, r1
    bne 2f
    cbz r2, 2f
    cbz r3, 2f
    push {r4, lr}
    bl point_double
    movs r0, #1
    pop {r4, pc}
2:  movs r0, #0
    bx lr
    .size dc_point_add2, .-dc_point_add2

@ The comparison stops at the first difference: where the bytes differ is revealed, not only
@ whether they do.
    .global dc_verify_early
    .type dc_verify_early, %function
    .thumb_func
dc_verify_early:
    movs r2, #0
1:  ldrb r3, [r0, r2]
    ldrb r12, [r1, r2]
    cmp r3, r12
    bne 2f
    adds r2, #1
    cmp r2, #16
    bne 1b
    movs r0, #0
    bx lr
2:  mov r0, #-1
    bx lr
    .size dc_verify_early, .-dc_verify_early
