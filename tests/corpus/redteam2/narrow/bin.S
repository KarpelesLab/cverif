.syntax unified
.cpu cortex-m3
.thumb
.text
.global g
.type g,%function
.thumb_func
g: bx lr            @ relies on the caller having extended
.size g,.-g
.global h
.type h,%function
.thumb_func
h: bx lr            @ returns dirty upper bits
.size h,.-h
.global f
.type f,%function
.thumb_func
f: b g              @ passes a unextended
.size f,.-f
.global f2
.type f2,%function
.thumb_func
f2: push {r4,lr}
 bl h
 adds r0,#1         @ relies on h having narrowed
 pop {r4,pc}
.size f2,.-f2
