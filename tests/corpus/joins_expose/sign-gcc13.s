@ is_zero_digest and sign_digest of src.c as GCC 13.3.1 (Arm GNU Toolchain 13.3.Rel1) builds them:
@ arm-none-eabi-gcc -mthumb -mcpu=cortex-m3 -Os -fstack-protector-all -ftrivial-auto-var-init=zero
@ (the code of Trezor One 1.14.3's is_zero_digest and zkp_ecdsa_sign_digest, with the names of
@ src.c; see tests/joins.rs)
        .cpu cortex-m3
        .arch armv7-m
        .fpu softvfp
        .eabi_attribute 20, 1
        .eabi_attribute 21, 1
        .eabi_attribute 23, 3
        .eabi_attribute 24, 1
        .eabi_attribute 25, 1
        .eabi_attribute 26, 1
        .eabi_attribute 30, 4
        .eabi_attribute 34, 1
        .eabi_attribute 18, 4
        .file   "src.c"
        .syntax unified
        .thumb
        .text
        .align  1
        .thumb_func
        .type   is_zero_digest, %function
is_zero_digest:
        push    {r4, lr}
        mov     r4, r0
        sub     sp, sp, #40
        ldr     r3, .Lz_guard
        movs    r2, #32
        movs    r1, #0
        add     r0, sp, #4
        ldr     r3, [r3]
        str     r3, [sp, #36]
        mov     r3, #0
        bl      memset
        movs    r2, #32
        mov     r0, r4
        add     r1, sp, #4
        bl      memcmp
        ldr     r3, .Lz_guard
        clz     r0, r0
        ldr     r2, [r3]
        ldr     r3, [sp, #36]
        eors    r2, r2, r3
        mov     r3, #0
        lsr     r0, r0, #5
        beq     .Lz_ok
        bl      __stack_chk_fail
.Lz_ok:
        add     sp, sp, #40
        pop     {r4, pc}
        .align  2
.Lz_guard:
        .word   __stack_chk_guard
        .size   is_zero_digest, .-is_zero_digest

        .align  1
        .global sign_digest
        .thumb_func
        .type   sign_digest, %function
sign_digest:
        push    {r4, r5, r6, r7, r8, r9, r10, fp, lr}
        mov     r7, r3
        sub     sp, sp, #132
        ldr     r3, .Ls_guard
        str     r1, [sp, #8]
        ldr     r3, [r3]
        str     r3, [sp, #124]
        mov     r3, #0
        ldrd    r10, r9, [sp, #168]
        ldr     r3, .Ls_curve
        mov     r8, r2
        cmp     r3, r0
        bne     .L_badcurve
        mov     r0, r2
        bl      is_zero_digest
        cmp     r0, #0
        bne     .L_zero
        bl      ctx_acquire
        clz     r3, r0
        mov     r6, r0
        lsrs    r3, r3, #5
.L_start:
        movs    r5, #0
        ldr     fp, .Ls_nonce
        str     r5, [sp, #20]
.L_loop:
        movw    r2, #9999
        uxth    r4, r5
        cmp     r4, r2
        bhi     .L_toomany
        cbnz    r3, .L_init
        mov     r0, r6
        bl      ctx_randomize
        subs    r3, r0, #0
        it      ne
        movne   r3, #1
.L_init:
        movs    r2, #65
        ldr     r1, .Ls_zero
        add     r0, sp, #24
        str     r3, [sp, #12]
        bl      memcpy
        ldr     r3, [sp, #12]
        cbnz    r3, .L_fail
        movs    r2, #32
        mov     r1, r3
        add     r0, sp, #92
        bl      memset
        cbz     r4, .L_first
        strh    r5, [sp, #92]
        add     r4, sp, #92
.L_first:
        ldr     r3, [fp]
        mov     r2, r8
        str     r3, [sp]
        mov     r0, r6
        ldr     r3, [sp, #8]
        str     r4, [sp, #4]
        add     r1, sp, #24
        bl      sign_recoverable
        cmp     r0, #1
        beq     .L_signed
.L_fail:
        movs    r4, #1
.L_wipe:
        movs    r1, #65
        add     r0, sp, #24
        bl      wipe
        cbnz    r4, .L_done
        cmp     r9, #0
        beq     .L_done
        mov     r1, r7
        ldrb    r0, [sp, #20]
        blx     r9
        adds    r5, r5, #1
        mov     r3, r0
        cmp     r0, #0
        beq     .L_loop
.L_done:
        cbz     r6, .L_released
        bl      ctx_release
.L_released:
        ldr     r3, .Ls_guard
        ldr     r2, [r3]
        ldr     r3, [sp, #124]
        eors    r2, r2, r3
        mov     r3, #0
        beq     .L_ret
        bl      __stack_chk_fail
.L_zero:
        movs    r6, #0
        movs    r3, #1
        b       .L_start
.L_toomany:
        movs    r3, #1
        b       .L_init
.L_signed:
        bl      ctx_read_only
        mov     r1, r7
        add     r3, sp, #24
        add     r2, sp, #20
        bl      serialize_compact
        cmp     r10, #0
        beq     .L_nopby
        ldr     r3, [sp, #20]
        strb    r3, [r10]
.L_nopby:
        subs    r4, r0, #1
        it      ne
        movne   r4, #1
        b       .L_wipe
.L_badcurve:
        movs    r4, #1
        b       .L_released
.L_ret:
        mov     r0, r4
        add     sp, sp, #132
        pop     {r4, r5, r6, r7, r8, r9, r10, fp, pc}
        .align  2
.Ls_guard:
        .word   __stack_chk_guard
.Ls_curve:
        .word   curve_k1
.Ls_nonce:
        .word   nonce_rfc6979
.Ls_zero:
        .word   .LC0
        .size   sign_digest, .-sign_digest

        .section .rodata
        .align  2
.LC0:
        .space  65

@ Defined in the image but not in the sources (as in the firmware, where they belong to a
@ library built without them).
        .global curve_k1
        .align  2
        .type   curve_k1, %object
        .size   curve_k1, 4
curve_k1:
        .word   1
        .global nonce_rfc6979
        .align  2
        .type   nonce_rfc6979, %object
        .size   nonce_rfc6979, 4
nonce_rfc6979:
        .word   0x080172c9
