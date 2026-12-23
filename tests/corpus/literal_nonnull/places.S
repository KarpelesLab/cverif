/* The two objects `follows` of `shared.c` compares, `&first + 1 == &second`, where the test
 * wants them: `second` right after `first`, or with -DAPART a word further. */
    .syntax unified
    .data
    .balign 4
    .global first
    .type first, %object
first:
    .word 1
    .size first, 4
#ifdef APART
    .word 3
#endif
    .global second
    .type second, %object
second:
    .word 2
    .size second, 4
#ifdef STRINGS
/* The bytes of the two literals `tail` of `shared.c` compares, apart and in this order,
 * where no code refers to them. */
    .section .rodata.strings, "a", %progbits
    .asciz "a tail"
    .asciz "tail"
#endif
