/* A run-time library in which one routine serves under both ABI names: __aeabi_uidiv and
   __aeabi_uidivmod are the same address (quotient in r0, remainder in r1), and likewise the
   signed pair.  The routines divide (long division, one step per bit, as libgcc's ARMv6-M
   division does it, unrolled): a call's meaning is the routine's only where its code is proved
   to have it, so the callers are PROVED only with routines that are. */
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
  /* One step at shift n: where (r0 >> n) >= r1, take r1 << n from r0; the quotient bit (the
     carry) goes into r2. */
  .macro step n
  lsrs r3, r0, #\n
  cmp r3, r1
  bcc 1f
  lsls r3, r1, #\n
  subs r0, r0, r3
1:
  adcs r2, r2
  .endm
  /* r0 / r1 in r0 and r0 % r1 in r1, unsigned; r2 and r3 changed, nothing else. */
  .macro udivmod
  movs r2, #0
  /* (Two ways to the first step, one where the divisor is above the dividend's top bit:
     where they join, the division starts.) */
  lsrs r3, r0, #31
  cmp r3, r1
  bcc 3f
3:
  step 31
  step 30
  step 29
  step 28
  step 27
  step 26
  step 25
  step 24
  step 23
  step 22
  step 21
  step 20
  step 19
  step 18
  step 17
  step 16
  step 15
  step 14
  step 13
  step 12
  step 11
  step 10
  step 9
  step 8
  step 7
  step 6
  step 5
  step 4
  step 3
  step 2
  step 1
  subs r1, r0, r1
  bcs 2f
  mov r1, r0
2:
  adcs r2, r2
  mov r0, r2
  .endm
  both __aeabi_uidiv __aeabi_uidivmod
  udivmod
  bx lr
  /* The magnitudes divided, the quotient given the sign of n ^ d and the remainder that of n
     (both kept in r12: the sign of n above, that of n ^ d in bit 0). */
  both __aeabi_idivmod __aeabi_idiv
  asrs r2, r0, #31
  lsls r2, r2, #1
  movs r3, r0
  eors r3, r1
  lsrs r3, r3, #31
  adds r2, r2, r3
  mov ip, r2
  asrs r2, r0, #31
  eors r0, r2
  subs r0, r0, r2
  asrs r2, r1, #31
  eors r1, r2
  subs r1, r1, r2
  udivmod
  mov r3, ip
  asrs r3, r3, #1
  bcc 4f
  negs r0, r0
  cmp r3, #0
4:
  bpl 5f
  negs r1, r1
5:
  bx lr
