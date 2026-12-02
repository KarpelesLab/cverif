.syntax unified
.cpu cortex-m3
.thumb
.text
.global f
.type f,%function
.thumb_func
f:
 push {r7, lr}
 bic r3, r0, #7
 add r7, sp, #0
 sub sp, sp, r3
 mov r1, r0
 mov r0, sp
 bl fill
 ldrb r0, [sp]
 mov sp, r7
 pop {r7, pc}
.size f,.-f
.global f2
.type f2,%function
.thumb_func
f2:
 push {r7, lr}
 adds r3, r0, #7
 bic r3, r3, #7
 add r7, sp, #0
 sub sp, sp, r3
 mov r1, r0
 add r0, sp, #4
 bl fill
 ldrb r0, [sp, #4]
 mov sp, r7
 pop {r7, pc}
.size f2,.-f2
.global f3
.type f3,%function
.thumb_func
f3:
 push {r7, lr}
 adds r3, r0, #7
 bic r3, r3, #7
 lsrs r2, r0, #12
 lsls r2, r2, #3
 subs r3, r3, r2
 add r7, sp, #0
 sub sp, sp, r3
 mov r1, r0
 mov r0, sp
 bl fill
 ldrb r0, [sp]
 mov sp, r7
 pop {r7, pc}
.size f3,.-f3
.global f4
.type f4,%function
.thumb_func
f4:
 push {r7, lr}
 adds r3, r0, #7
 bic r3, r3, #7
 add r7, sp, #0
 sub sp, sp, r3
 mov r1, r0
 mov r0, sp
 bl fill
 ldrb r0, [sp]
 mov sp, r7
 pop {r7, pc}
.size f4,.-f4
