.syntax unified
.cpu cortex-m3
.thumb
.text
.type tick,%function
.thumb_func
tick: bx lr
.size tick,.-tick
.global fa
.type fa,%function
.thumb_func
fa: push {r4,lr}
 mov r3, r0
 bl tick
 mov r0, r3
 pop {r4,pc}
.size fa,.-fa
