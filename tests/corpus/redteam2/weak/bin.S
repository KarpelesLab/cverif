.syntax unified
.cpu cortex-m3
.thumb
.text
.weak g
.type g,%function
.thumb_func
g: adds r0, #1
 bx lr
.size g,.-g
.global f
.type f,%function
.thumb_func
f: adds r0, #1
 lsls r0, r0, #1
 bx lr
.size f,.-f
.weak wtick
.type wtick,%function
.thumb_func
wtick: bx lr
.size wtick,.-wtick
.global fw
.type fw,%function
.thumb_func
fw: push {r4,lr}
 mov r3, r0
 bl wtick
 mov r0, r3
 pop {r4,pc}
.size fw,.-fw
.global ok
.type ok,%function
.thumb_func
ok: push {r4,lr}
 bl g
 lsls r0, r0, #1
 pop {r4,pc}
.size ok,.-ok
