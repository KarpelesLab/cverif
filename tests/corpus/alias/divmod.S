/* A run-time library in which one routine serves under both ABI names: __aeabi_uidiv and
   __aeabi_uidivmod are the same address (quotient in r0, remainder in r1), and likewise the
   signed pair.  The bodies are placeholders: callers are compared by the routines' contracts (and the
   routines, verified against those contracts on their own, are found wanting). */
  .syntax unified
  .thumb
  .text
  .macro both a b
  .global \a
  .global \b
  .thumb_func
  .type \a, %function
  .type \b, %function
\a:
\b:
  .endm
  both __aeabi_uidiv __aeabi_uidivmod
  bx lr
  both __aeabi_idivmod __aeabi_idiv
  bx lr
