.syntax unified
.cpu cortex-m3
.thumb
.text
@ The call that may return twice is made by a function the compiler inlined.
.global f
.type f,%function
.thumb_func
@ right: x lives in a callee-saved register
f: push {r0,r1,r4,lr}
 adds r4, r1, #1
 bl setjmp
 cbnz r0, 1f
 add r0, sp, #4
 bl work
 movs r0, #0
 b 2f
1: mov r0, r4
2: add sp, #8
 pop {r4,pc}
.size f,.-f
.global f2
.type f2,%function
.thumb_func
@ wrong: x lives in a slot that the first-return path overwrites before work() jumps back
f2: push {r0,r1,r4,lr}
 adds r1, #1
 str r1, [sp, #0]
 bl setjmp
 cbnz r0, 1f
 str r0, [sp, #0]
 add r0, sp, #4
 bl work
 movs r0, #0
 b 2f
1: ldr r0, [sp, #0]
2: add sp, #8
 pop {r4,pc}
.size f2,.-f2
.global f3
.type f3,%function
.thumb_func
@ wrong: another value after the second return
f3: push {r0,r1,r4,lr}
 adds r4, r1, #1
 bl setjmp
 cbnz r0, 1f
 add r0, sp, #4
 bl work
 movs r0, #0
 b 2f
1: adds r0, r4, #1
2: add sp, #8
 pop {r4,pc}
.size f3,.-f3
.type try2,%function
.thumb_func
@ y lives in try2's frame, which is gone by the time h calls work(0): a jump back from
@ there would be to an activation that has ended (undefined), so nothing reads it then
try2: push {r0,r1,r4,lr}
 ldr r3, [r1]
 str r3, [sp, #0]
 bl setjmp
 cbnz r0, 1f
 ldr r0, [sp, #4]
 bl work
 movs r0, #0
 b 2f
1: ldr r0, [sp, #0]
2: add sp, #8
 pop {r4,pc}
.size try2,.-try2
.global h
.type h,%function
.thumb_func
h: push {r0,r1,r4,lr}
 add r1, sp, #4
 bl try2
 mov r4, r0
 movs r0, #0
 bl work
 mov r0, r4
 add sp, #8
 pop {r4,pc}
.size h,.-h
