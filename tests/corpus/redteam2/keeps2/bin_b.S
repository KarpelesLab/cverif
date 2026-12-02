.syntax unified
.cpu cortex-m3
.thumb
.text
.type tick,%function
.thumb_func
tick: movs r3, #0
 bx lr
.size tick,.-tick
.global fb
.type fb,%function
.thumb_func
fb: push {r4,lr}
 mov r3, r0
 bl tick
 mov r0, r3
 pop {r4,pc}
.size fb,.-fb
