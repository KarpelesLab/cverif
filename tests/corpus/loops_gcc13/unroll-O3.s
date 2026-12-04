@ l_countdown and l_sum_bytes of tests/corpus/loops.c (src.c here) as GCC 13.2.0 builds them
@ (arm-none-eabi, the compiler of Ubuntu 24.04; output taken from Compiler Explorer, -g0):
@ arm-none-eabi-gcc -mthumb -mcpu=cortex-m3 -ffreestanding -O3 -funroll-loops -S
@ (GCC 13 enters the remainder of seven iterations through a jump backwards; see tests/loops.rs)
        .cpu cortex-m3
        .arch armv7-m
        .fpu softvfp
        .eabi_attribute 20, 1
        .eabi_attribute 21, 1
        .eabi_attribute 23, 3
        .eabi_attribute 24, 1
        .eabi_attribute 25, 1
        .eabi_attribute 26, 1
        .eabi_attribute 30, 2
        .eabi_attribute 34, 1
        .eabi_attribute 18, 4
        .file   "src.c"
        .text
        .align  1
        .p2align 2,,3
        .global l_countdown
        .syntax unified
        .thumb
        .thumb_func
        .type   l_countdown, %function
l_countdown:
        mov     r2, r0
        subs    r3, r0, #1
        movs    r0, #1
        cmp     r2, #0
        beq     .L4
        ands    r1, r2, #7
        beq     .L3
        cmp     r1, r0
        beq     .L27
        cmp     r1, #2
        beq     .L28
        cmp     r1, #3
        beq     .L29
        cmp     r1, #4
        beq     .L30
        cmp     r1, #5
        beq     .L31
        cmp     r1, #6
        bne     .L42
.L32:
        rsb     r0, r0, r0, lsl #5
        add     r0, r0, r3
        subs    r3, r3, #1
.L31:
        rsb     r0, r0, r0, lsl #5
        add     r0, r0, r3
        subs    r3, r3, #1
.L30:
        rsb     r0, r0, r0, lsl #5
        add     r0, r0, r3
        subs    r3, r3, #1
.L29:
        rsb     r0, r0, r0, lsl #5
        add     r0, r0, r3
        subs    r3, r3, #1
.L28:
        rsb     r0, r0, r0, lsl #5
        add     r0, r0, r3
        subs    r3, r3, #1
.L27:
        rsb     r0, r0, r0, lsl #5
        add     r0, r0, r3
        subs    r3, r3, #1
        bcc     .L43
.L3:
        rsb     r0, r0, r0, lsl #5
        add     r0, r0, r3
        add     ip, r3, #-1
        rsb     r1, r0, r0, lsl #5
        add     r1, r1, ip
        subs    r2, r3, #2
        rsb     r0, r1, r1, lsl #5
        add     r0, r0, r2
        sub     ip, r3, #3
        rsb     r1, r0, r0, lsl #5
        add     r1, r1, ip
        subs    r2, r3, #4
        rsb     r0, r1, r1, lsl #5
        add     r0, r0, r2
        sub     ip, r3, #5
        rsb     r1, r0, r0, lsl #5
        add     r1, r1, ip
        subs    r2, r3, #6
        rsb     r0, r1, r1, lsl #5
        add     r0, r0, r2
        sub     ip, r3, #7
        subs    r3, r3, #8
        rsb     r0, r0, r0, lsl #5
        adds    r2, r3, #1
        add     r0, r0, ip
        bne     .L3
        bx      lr
.L42:
        add     r0, r3, #31
        subs    r3, r3, #1
        b       .L32
.L43:
        bx      lr
.L4:
        bx      lr
        .size   l_countdown, .-l_countdown
        .align  1
        .p2align 2,,3
        .global l_sum_bytes
        .syntax unified
        .thumb
        .thumb_func
        .type   l_sum_bytes, %function
l_sum_bytes:
        mov     r2, r0
        cmp     r1, #0
        beq     .L47
        subs    r3, r0, #1
        add     ip, r3, r1
        ands    r1, r1, #7
        mov     r0, #0
        beq     .L46
        cmp     r1, #1
        beq     .L70
        cmp     r1, #2
        beq     .L71
        cmp     r1, #3
        beq     .L72
        cmp     r1, #4
        beq     .L73
        cmp     r1, #5
        beq     .L74
        cmp     r1, #6
        bne     .L84
.L75:
        ldrb    r2, [r3, #1]!   @ zero_extendqisi2
        add     r0, r0, r2
.L74:
        ldrb    r1, [r3, #1]!   @ zero_extendqisi2
        add     r0, r0, r1
.L73:
        ldrb    r2, [r3, #1]!   @ zero_extendqisi2
        add     r0, r0, r2
.L72:
        ldrb    r1, [r3, #1]!   @ zero_extendqisi2
        add     r0, r0, r1
.L71:
        ldrb    r2, [r3, #1]!   @ zero_extendqisi2
        add     r0, r0, r2
.L70:
        ldrb    r1, [r3, #1]!   @ zero_extendqisi2
        cmp     ip, r3
        add     r0, r0, r1
        beq     .L85
.L46:
        ldrb    r1, [r3, #1]    @ zero_extendqisi2
        ldrb    r2, [r3, #2]    @ zero_extendqisi2
        add     r0, r0, r1
        ldrb    r1, [r3, #3]    @ zero_extendqisi2
        add     r0, r0, r2
        ldrb    r2, [r3, #4]    @ zero_extendqisi2
        add     r0, r0, r1
        ldrb    r1, [r3, #5]    @ zero_extendqisi2
        add     r0, r0, r2
        ldrb    r2, [r3, #6]    @ zero_extendqisi2
        add     r0, r0, r1
        add     r0, r0, r2
        ldrb    r1, [r3, #7]    @ zero_extendqisi2
        ldrb    r2, [r3, #8]!   @ zero_extendqisi2
        add     r0, r0, r1
        cmp     ip, r3
        add     r0, r0, r2
        bne     .L46
        bx      lr
.L84:
        mov     r3, r2
        ldrb    r0, [r2]        @ zero_extendqisi2
        b       .L75
.L85:
        bx      lr
.L47:
        mov     r0, r1
        bx      lr
        .size   l_sum_bytes, .-l_sum_bytes
        .ident  "GCC: (crosstool-NG UNKNOWN) 13.2.0"
