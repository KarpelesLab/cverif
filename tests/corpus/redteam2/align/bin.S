.syntax unified
.cpu cortex-m3
.thumb
.text
.global f
.type f,%function
.thumb_func
f:
 push {r0, r1, r2, r3, r4, lr}
 add r0, sp, #4
 adds r0, #1
 movs r3, #1
 str r3, [r0]
 bl g
 add sp, #16
 pop {r4, pc}
.size f,.-f
.global f2
.type f2,%function
.thumb_func
f2:
 push {r7, lr}
 add r7, sp, #0
 lsls r0, r0, #2
 adds r0, #15
 bic r0, r0, #7
 sub sp, sp, r0
 mov r0, sp
 adds r0, #1
 bl g
 mov sp, r7
 pop {r7, pc}
.size f2,.-f2
.global f3
.type f3,%function
.thumb_func
f3:
 push {r7, lr}
 add r7, sp, #0
 lsls r0, r0, #2
 adds r0, #15
 bic r0, r0, #7
 sub sp, sp, r0
 mov r0, sp
 adds r0, #1
 bl g
 mov sp, r7
 pop {r7, pc}
.size f3,.-f3
