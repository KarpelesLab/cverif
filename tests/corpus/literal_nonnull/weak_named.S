/* Undefined weak symbols that no relocation applies, which the source names: `hook` and
 * `flag` are in the symbol table for an `R_ARM_NONE` each (UNLOADED: for a word of a
 * section that is not loaded), so the code cannot depend on them, and `called` and
 * `tested` return their argument whatever the link does.  The source (`weak_named.c`)
 * returns 81 and 82 where the link leaves them undefined.  `plain` names neither. */
    .syntax unified
    .thumb
    .text
    .weak   hook
    .weak   flag
    .global called
    .type   called, %function
    .thumb_func
called:
#ifndef UNLOADED
    .reloc  ., R_ARM_NONE, hook
#endif
    bx      lr
    .size   called, .-called
    .global tested
    .type   tested, %function
    .thumb_func
tested:
#ifndef UNLOADED
    .reloc  ., R_ARM_NONE, flag
#endif
    bx      lr
    .size   tested, .-tested
    .global plain
    .type   plain, %function
    .thumb_func
plain:
    adds    r0, #1
    bx      lr
    .size   plain, .-plain
#ifdef UNLOADED
    .section .note.names
    .word   hook
    .word   flag
#endif
