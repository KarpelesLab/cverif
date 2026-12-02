.syntax unified
.cpu cortex-m3
.thumb
.text
.global f
.type f,%function
.thumb_func
f: mrs r0, primask
 cpsid i
 mrs r1, primask
 movs r0, #0
 bx lr
.size f,.-f
.global f2
.type f2,%function
.thumb_func
f2: push {r4,lr}
 mrs r4, primask
 bl ext
 mrs r1, primask
 movs r0, #0
 pop {r4,pc}
.size f2,.-f2
.global f3
.type f3,%function
.thumb_func
f3: mrs r0, primask
 mrs r1, primask
 movs r0, #0
 bx lr
.size f3,.-f3
