 .syntax unified
 .thumb
 .text
.macro fn name
 .global \name
 .thumb_func
 .type \name, %function
\name:
.endm
fn g1
 push {r4, lr}
 str r0, [sp, #-8]
 bl ext
 ldr r0, [sp, #-8]
 pop {r4, pc}
 .size g1, .-g1
fn g2
 str r0, [sp, #-8]
 svc #1
 ldr r0, [sp, #-8]
 bx lr
 .size g2, .-g2
fn g3
 str r0, [sp, #-8]
 wfi
 ldr r0, [sp, #-8]
 bx lr
 .size g3, .-g3
fn g4
 str r0, [sp, #-8]
 cpsie i
 ldr r0, [sp, #-8]
 bx lr
 .size g4, .-g4
fn g5
 str r0, [sp, #-8]
 cpsid i
 ldr r0, [sp, #-8]
 bx lr
 .size g5, .-g5
fn g6
 str r0, [sp, #-8]
 ldr r0, [sp, #-8]
 bx lr
 .size g6, .-g6
