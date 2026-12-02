.syntax unified
.cpu cortex-m3
.thumb
.text
.global g
.type g,%function
.thumb_func
g: adds r0,#1
 bx lr
.size g,.-g
.global f
.type f,%function
.thumb_func
f: push {r4,lr}
 b g
.size f,.-f
.global f2
.type f2,%function
.thumb_func
f2: movs r4,#0
 b g
.size f2,.-f2
.global f3
.type f3,%function
.thumb_func
f3: push {r4,lr}
 bl g+2
 pop {r4,pc}
.size f3,.-f3
