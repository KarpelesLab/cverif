/* Tail calls through a register formed from the pc: jumps to other functions, which discovery
   must not take into the function that jumps.  back() goes to one of two functions before it
   (outside its extent); fwd() to one of two functions after it that are called directly as
   well (entries of their own).  The constants are distances in this layout, which the test
   checks against the symbols. */
  .syntax unified
  .thumb
  .text
  .p2align 2
  .global back
  .global fwd
  .global op_twice
  .global op_neg
  .thumb_func
op_inc:
  adds r0, #1
  bx lr
  .thumb_func
op_dec:
  subs r0, #1
  bx lr

/* back(x, k): op_inc(x) if k is 0, op_dec(x) otherwise. */
  .p2align 2
  .thumb_func
  .type back, %function
back:
  adr r2, fwd
  subs r2, #19 /* to op_inc + 1 (fwd - op_inc = 20) */
  cmp r1, #0
  beq 1f
  adds r2, #4 /* op_dec - op_inc */
1:
  bx r2
  .size back, . - back

/* fwd(x, k): op_twice(x) if k is 0, op_neg(x) otherwise. */
  .p2align 2
  .thumb_func
  .type fwd, %function
fwd:
  adr r2, op_twice
  adds r2, #1
  cmp r1, #0
  beq 2f
  adds r2, #4 /* op_neg - op_twice */
2:
  bx r2
  .size fwd, . - fwd

  .p2align 2
  .thumb_func
  .type op_twice, %function
op_twice:
  lsls r0, r0, #1
  bx lr
  .size op_twice, . - op_twice
  .thumb_func
  .type op_neg, %function
op_neg:
  rsbs r0, r0, #0
  bx lr
  .size op_neg, . - op_neg

