/* An object whose only reference to an undefined weak symbol is relative to the place
 * (R_ARM_REL32): what a link that leaves the symbol undefined makes of it is not modelled,
 * so nothing of the object is proved.  `plain` is `int plain(int v) { return v + 1; }`. */
    .syntax unified
    .thumb
    .text
    .weak   elsewhere
    .global plain
    .type   plain, %function
    .thumb_func
plain:
    adds    r0, #1
    bx      lr
    .size   plain, .-plain
    .balign 4
    .word   elsewhere - .
