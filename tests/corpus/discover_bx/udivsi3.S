/* The ARMv6-M code of compiler-rt's __udivsi3 / __aeabi_uidiv (LLVM 18, unchanged on main;
   compiler-rt is under the Apache License 2.0 with LLVM Exceptions), written out again
   instruction for instruction: assembled, its bytes are those of the library's object.
   After the special cases it narrows the quotient's top bit in five steps and jumps with
   `bx r2` into the middle of 32 unrolled blocks of 10 bytes, at an address formed from the
   pc: one routine of 418 bytes whose second part only a computed jump reaches. */
  .syntax unified
  .thumb
  .text
  .p2align 2
  .global __udivsi3
  .global __aeabi_uidiv
  .thumb_func
  .type __udivsi3, %function
  .type __aeabi_uidiv, %function
__udivsi3:
__aeabi_uidiv:
  cmp r1, #1
  bcc 9f
  bne 1f
  bx lr
1:
  cmp r0, r1
  bhs 2f
  movs r0, #0
  bx lr
2:
  mov r2, r0
  mov ip, r0
  adr r0, 8f
  adds r0, #1
  .irp shift, 16, 8, 4, 2
  lsrs r3, r2, #\shift
  cmp r3, r1
  blo 3f
  movs r2, r3
  subs r0, #(10 * \shift)
3:
  .endr
  lsrs r3, r2, #1
  cmp r3, r1
  blo 4f
  subs r0, #10
4:
  movs r2, r0
  mov r0, ip
  movs r3, #0
  bx r2
9:
  movs r0, #0
  push {r7, lr}
  bl __aeabi_idiv0
  pop {r7, pc}
  .p2align 2
  .inst.n 0xbf00 /* nop */
  /* Block i (31 down to 1) subtracts the divisor shifted by i where it fits. */
  .irp i, 31, 30, 29, 28, 27, 26, 25, 24, 23, 22, 21, 20, 19, 18, 17, 16, 15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1
  lsls r2, r1, #\i
  cmp r0, r2
  bcc 5f
  subs r0, r0, r2
5:
  adcs r3, r3
  .endr
8:
  movs r2, r1
  cmp r0, r2
  bcc 6f
  subs r0, r0, r2
6:
  adcs r3, r3
  mov r0, r3
  bx lr
  .size __udivsi3, . - __udivsi3
  .size __aeabi_uidiv, . - __aeabi_uidiv
