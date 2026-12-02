.syntax unified
.cpu cortex-m3
.thumb
.text
.global f2
.type f2,%function
.thumb_func
f2:
 push {r0,r1,r4,lr}
 adds r1, #1
 str r1, [sp, #0]
 bl setjmp
 cbnz r0, 1f
 add sp, #8
 bl work
 movs r0, #0
 pop {r4,pc}
1: ldr r0, [sp, #0]
 add sp, #8
 pop {r4,pc}
.size f2,.-f2
