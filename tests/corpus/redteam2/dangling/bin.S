.syntax unified
.cpu cortex-m3
.thumb
.text
@ Values computed from the address of a local: any place in the function's own frame will do.
.global usage
.type usage,%function
.thumb_func
usage: sub sp, #8
 ldr r0, =top
 ldr r0, [r0]
 add r1, sp, #4
 subs r0, r0, r1
 add sp, #8
 bx lr
.size usage,.-usage
.ltorg
.global usage2
.type usage2,%function
.thumb_func
@ wrong: an address below the frame
usage2: sub sp, #8
 ldr r0, =top
 ldr r0, [r0]
 sub r1, sp, #8
 subs r0, r0, r1
 add sp, #8
 bx lr
.size usage2,.-usage2
.ltorg
.global mark
.type mark,%function
.thumb_func
mark: sub sp, #8
 ldr r3, =top
 mov r2, sp
 str r2, [r3]
 add sp, #8
 bx lr
.size mark,.-mark
.ltorg
.global mark2
.type mark2,%function
.thumb_func
@ wrong: an address that is not aligned for an int
mark2: sub sp, #8
 ldr r3, =top
 add r2, sp, #2
 str r2, [r3]
 add sp, #8
 bx lr
.size mark2,.-mark2
.ltorg
.global put
.type put,%function
.thumb_func
put: push {r2, r3}
 add r3, sp, #0
 add r3, r1
 add r1, r0
1: cmp r0, r1
 beq 2f
 ldrb r2, [r3, #-1]!
 strb r2, [r0], #1
 b 1b
2: add sp, #8
 bx lr
.size put,.-put
.global put2
.type put2,%function
.thumb_func
@ wrong: copies the bytes next to `val`
put2: push {r2, r3}
 add r3, sp, #4
 add r3, r1
 add r1, r0
1: cmp r0, r1
 beq 2f
 ldrb r2, [r3, #-1]!
 strb r2, [r0], #1
 b 1b
2: add sp, #8
 bx lr
.size put2,.-put2
.bss
.global top
.type top,%object
.size top,4
top: .space 4
