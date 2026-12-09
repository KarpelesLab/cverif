 .syntax unified
 .thumb
 .text
.macro fn name
 .global \name
 .thumb_func
 .type \name, %function
\name:
.endm
@ The wrong ones release the array (what `fill` wrote to it is unknown contents, the
@ source's) before the call of `g`, then read it below the stack pointer: a hazard, but
@ `g`'s own frame goes there, so what it read is not the array.
@ Unknown contents below the stack pointer at a call.
fn k1
 push {r4, r5, r7, lr}
 subs r3, r0, #1
 cmp r3, #63
 mov r1, r0
 add r7, sp, #0
 bhi 1f
 adds r3, r0, #7
 bic r3, r3, #7
 sub sp, sp, r3
 mov r0, sp
 mov r4, sp
 bl fill
 mov sp, r7
 bl g
 ldrb r0, [r4]
 pop {r4, r5, r7, pc}
1:
 movs r0, #0
 pop {r4, r5, r7, pc}
 .size k1, .-k1
@ The same with a store through a pointer of unknown target, which may land in the array.
fn k2
 push {r4, r5, r7, lr}
 mov r5, r1
 subs r3, r0, #1
 cmp r3, #63
 mov r1, r0
 add r7, sp, #0
 bhi 1f
 adds r3, r0, #7
 bic r3, r3, #7
 sub sp, sp, r3
 mov r0, sp
 mov r4, sp
 bl fill
 movs r3, #5
 strb r3, [r5]
 mov sp, r7
 bl g
 ldrb r0, [r4]
 pop {r4, r5, r7, pc}
1:
 movs r0, #0
 pop {r4, r5, r7, pc}
 .size k2, .-k2
@ The controls: the array is read before it is released and `g` called.
fn ok1
 push {r4, r5, r7, lr}
 subs r3, r0, #1
 cmp r3, #63
 mov r1, r0
 add r7, sp, #0
 bhi 1f
 adds r3, r0, #7
 bic r3, r3, #7
 sub sp, sp, r3
 mov r0, sp
 bl fill
 ldrb r4, [sp]
 mov sp, r7
 bl g
 mov r0, r4
 pop {r4, r5, r7, pc}
1:
 movs r0, #0
 pop {r4, r5, r7, pc}
 .size ok1, .-ok1
fn ok2
 push {r4, r5, r7, lr}
 mov r5, r1
 subs r3, r0, #1
 cmp r3, #63
 mov r1, r0
 add r7, sp, #0
 bhi 1f
 adds r3, r0, #7
 bic r3, r3, #7
 sub sp, sp, r3
 mov r0, sp
 bl fill
 movs r3, #5
 strb r3, [r5]
 ldrb r4, [sp]
 mov sp, r7
 bl g
 mov r0, r4
 pop {r4, r5, r7, pc}
1:
 movs r0, #0
 pop {r4, r5, r7, pc}
 .size ok2, .-ok2
@ Released and read below the stack pointer with no call in between: a hazard, verified
@ where no exception is taken.
fn ok3
 push {r4, r5, r7, lr}
 subs r3, r0, #1
 cmp r3, #63
 mov r1, r0
 add r7, sp, #0
 bhi 1f
 adds r3, r0, #7
 bic r3, r3, #7
 sub sp, sp, r3
 mov r0, sp
 mov r4, sp
 bl fill
 mov sp, r7
 ldrb r0, [r4]
 pop {r4, r5, r7, pc}
1:
 movs r0, #0
 pop {r4, r5, r7, pc}
 .size ok3, .-ok3
