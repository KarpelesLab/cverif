@ `realign_below.c` as gcc -Os builds it for the Cortex-M3.  The local is placed at a
@ stack address rounded down at run time (`bic r4, r4, #15`), so the function is verified
@ once per phase of the stack pointer's low bits.  MUTANT=1 releases the frame before the
@ last read of the local: the read is below the stack pointer (an exception taken in
@ between overwrites it), a hazard, and a difference with `strict_stack`.  MUTANT=2 passes
@ the value through the word 8 bytes below the local: above the stack pointer where the
@ entry stack pointer is a multiple of 16, below it where it is 8 more (only in that
@ phase).
 .syntax unified
 .thumb
 .text
 .align 1
 .global rb
 .thumb_func
 .type rb, %function
rb:
 push {r4, r5, lr}
 mov r5, r0
 sub sp, sp, #92
 add r4, sp, #15
 bic r4, r4, #15
 movs r2, #80
 movs r1, #0
 mov r0, r4
 bl memset
 mov r0, r4
 mov r1, r5
 bl mul
#if MUTANT == 1
 add sp, sp, #92
 ldr r0, [r4]
#elif MUTANT == 2
 ldr r0, [r4]
 str r0, [r4, #-8]
 ldr r0, [r4, #-8]
 add sp, sp, #92
#else
 ldr r0, [r4]
 add sp, sp, #92
#endif
 pop {r4, r5, pc}
 .size rb, .-rb
