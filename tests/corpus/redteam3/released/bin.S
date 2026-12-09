 .syntax unified
 .thumb
 .text
.macro fn name
 .global \name
 .thumb_func
 .type \name, %function
\name:
.endm
@ Each wrong one stores a value while it is above the stack pointer, moves the stack
@ pointer above it (an exception may then overwrite it), moves it back down and reads it:
@ what an exception left there, not the value.
@ A word, the bytes released only partly stored.
fn r1
 sub sp, #8
 str r0, [sp]
 add sp, #8
 sub sp, #8
 ldr r0, [sp]
 add sp, #8
 bx lr
 .size r1, .-r1
@ Every byte released stored.
fn r2
 sub sp, #8
 strd r0, r1, [sp]
 add sp, #8
 sub sp, #8
 ldr r0, [sp]
 add sp, #8
 bx lr
 .size r2, .-r2
@ Released by a pop.
fn r3
 push {r0}
 pop {r2}
 sub sp, #4
 ldr r0, [sp]
 add sp, #4
 bx lr
 .size r3, .-r3
@ Released by a load-multiple with writeback.
fn r4
 sub sp, #8
 strd r0, r1, [sp]
 ldmia sp!, {r2, r3}
 sub sp, #8
 ldr r0, [sp]
 add sp, #8
 bx lr
 .size r4, .-r4
@ Released by a move to the stack pointer.
fn r5
 mov r2, sp
 sub sp, #8
 strd r0, r1, [sp]
 mov sp, r2
 sub sp, #8
 ldr r0, [sp]
 add sp, #8
 bx lr
 .size r5, .-r5
@ A stack pointer moved by a computed distance.
fn r6
 mov r2, sp
 uxtb r1, r1
 lsls r1, r1, #3
 adds r1, #8
 sub.w sp, sp, r1
 str r0, [sp]
 mov sp, r2
 sub.w sp, sp, r1
 ldr r0, [sp]
 mov sp, r2
 bx lr
 .size r6, .-r6
@ Half of a doubleword released, the half released read.
fn r7
 sub sp, #8
 strd r0, r1, [sp]
 add sp, #4
 sub sp, #4
 ldr r0, [sp]
 add sp, #8
 bx lr
 .size r7, .-r7
@ The stack pointer realigned at run time (clang's shape for a local aligned on 16 bytes),
@ the value stored, the stack pointer restored from the frame pointer (a rise by a computed
@ distance), realigned again and the value read back.
fn r8
 push {r4, r7, lr}
 add r7, sp, #4
 sub sp, #36
 mov r4, sp
 bic r4, r4, #15
 mov sp, r4
 str r0, [sp]
 sub.w r4, r7, #4
 mov sp, r4
 sub sp, #36
 mov r4, sp
 bic r4, r4, #15
 mov sp, r4
 ldr r0, [sp]
 sub.w r4, r7, #4
 mov sp, r4
 pop {r4, r7, pc}
 .size r8, .-r8
@ The controls.  What was read never went below the stack pointer.
fn ok1
 sub sp, #8
 str r0, [sp]
 ldr r0, [sp]
 add sp, #8
 bx lr
 .size ok1, .-ok1
@ Stored again once the stack pointer is back down.
fn ok2
 sub sp, #8
 str r0, [sp]
 add sp, #8
 sub sp, #8
 str r1, [sp]
 ldr r0, [sp]
 add sp, #8
 bx lr
 .size ok2, .-ok2
@ Half of a doubleword released, the half kept read.
fn ok3
 sub sp, #8
 strd r0, r1, [sp]
 add sp, #4
 sub sp, #4
 ldr r0, [sp, #4]
 add sp, #8
 bx lr
 .size ok3, .-ok3
@ A computed distance, the value stored again.
fn ok4
 mov r2, sp
 uxtb r1, r1
 lsls r1, r1, #3
 adds r1, #8
 sub.w sp, sp, r1
 str r0, [sp]
 mov sp, r2
 sub.w sp, sp, r1
 str r0, [sp]
 ldr r0, [sp]
 mov sp, r2
 bx lr
 .size ok4, .-ok4
@ Read below the stack pointer after the release: a hazard, verified where no exception is
@ taken (what was stored is still there then).
fn ok5
 sub sp, #8
 str r0, [sp]
 add sp, #8
 ldr r0, [sp, #-8]
 bx lr
 .size ok5, .-ok5
@ The same realigned shape, the value read before the stack pointer is restored.
fn ok6
 push {r4, r7, lr}
 add r7, sp, #4
 sub sp, #36
 mov r4, sp
 bic r4, r4, #15
 mov sp, r4
 str r0, [sp]
 ldr r0, [sp]
 sub.w r4, r7, #4
 mov sp, r4
 pop {r4, r7, pc}
 .size ok6, .-ok6
