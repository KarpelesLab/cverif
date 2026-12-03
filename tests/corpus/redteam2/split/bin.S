.syntax unified
.cpu cortex-m3
.thumb
.text
@ The structure `st` was broken up into one object per member in use (as LLVM does).
.global set
.type set,%function
.thumb_func
set: ldr r3, =st.0
 str r0, [r3]
 ldr r3, =st.1
 movs r2, #1
 strb r2, [r3]
 bx lr
.size set,.-set
.ltorg
.global get
.type get,%function
.thumb_func
get: ldr r3, =st.0
 ldr r0, [r3]
 ldr r3, =st.2
 ldr r3, [r3]
 add r0, r3
 bx lr
.size get,.-get
.ltorg
.global get2
.type get2,%function
.thumb_func
@ wrong: reads the first member twice
get2: ldr r3, =st.0
 ldr r0, [r3]
 lsls r0, r0, #1
 bx lr
.size get2,.-get2
.ltorg
.global get3
.type get3,%function
.thumb_func
@ wrong: reads the last member where the source reads `c`
get3: ldr r3, =st.2
 ldrb r0, [r3]
 bx lr
.size get3,.-get3
.ltorg
.bss
.type st.0,%object
.size st.0,4
st.0: .space 4
.type st.1,%object
.size st.1,1
st.1: .space 1
.balign 4
.type st.2,%object
.size st.2,4
st.2: .space 4
