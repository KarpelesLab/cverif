.syntax unified
.cpu cortex-m3
.thumb
.text
.global f
.type f,%function
.thumb_func
f:
 push {r4, r7, lr}
 add r7, sp, #0
 adds r0, #7
 bic r0, r0, #7
 sub sp, sp, r0
 movs r3, #1
 str r3, [sp]
 mov r0, sp
 bl use
 movs r3, #2
 str r3, [sp]
 mov r0, sp
 bl use
 mov sp, r7
 pop {r4, r7, pc}
.size f,.-f
.global f2
.type f2,%function
.thumb_func
f2:
 push {r4, r7, lr}
 add r7, sp, #0
 lsls r0, r0, #2
 adds r0, #7
 bic r0, r0, #7
 sub sp, sp, r0
 movs r3, #0
 str r3, [sp]
 mov r0, sp
 bl use
 movs r3, #1
 str r3, [sp]
 mov r0, sp
 bl use
 mov sp, r7
 pop {r4, r7, pc}
.size f2,.-f2
