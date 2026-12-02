.syntax unified
.cpu cortex-m3
.thumb
.text
.global f2
.type f2,%function
.thumb_func
@ keeps x in r1 (caller-saved) across setjmp: wrong on the second return
f2: push {r4,lr}
 adds r4, r1, #1
 bl setjmp
 cbnz r0, 1f
 movs r4, #0        @ clobbers the callee-saved copy of x on the first-return path...
 bl work            @ ...work longjmps: r4 restored by longjmp to its value at setjmp, fine
 movs r0, #0
 pop {r4,pc}
1: mov r0, r4
 pop {r4,pc}
.size f2,.-f2
.global f
.type f,%function
.thumb_func
@ x kept in a frame slot that the first-return path overwrites before work() longjmps
f: push {r0,r1,r4,lr}
 adds r1, #1
 str r1, [sp, #0]
 bl setjmp
 cbnz r0, 1f
 str r0, [sp, #0]    @ overwrite x's slot
 add r0, sp, #4
 bl work
 movs r0, #0
 add sp, #8
 pop {r4,pc}
1: ldr r0, [sp, #0]
 add sp, #8
 pop {r4,pc}
.size f,.-f
