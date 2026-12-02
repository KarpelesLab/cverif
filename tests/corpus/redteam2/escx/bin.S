.syntax unified
.cpu cortex-m3
.thumb
.text
.global f
.type f,%function
.thumb_func
f: push {r0, r1, r2, lr}
 movs r3, #1
 str r3, [sp, #4]
 add r0, sp, #4
 bl g
 movs r3, #2
 str r3, [sp, #4]
 bl h
 movs r0, #2
 add sp, #12
 pop {pc}
.size f,.-f
.global f5
.type f5,%function
.thumb_func
f5: push {r0, r1, r2, lr}
 movs r3, #1
 str r3, [sp, #4]
 add r0, sp, #4
 bl g
 movs r3, #2
 str r3, [sp, #4]
 bl h
 bl h
 movs r3, #3
 str r3, [sp, #4]
 ldr r0, [sp, #4]
 add sp, #12
 pop {pc}
.size f5,.-f5
