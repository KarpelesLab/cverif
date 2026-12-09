/* Issue #131: a division wrapper of the program's own that refuses a zero divisor, then
   divides with libgcc's `__udivsi3` and computes the remainder from the quotient: what
   `__aeabi_uidivmod` returns (quotient in r0, remainder in r1).  Linked under the run-time
   ABI's names with `--defsym`.  BAD=0 as it is; BAD=1 a remainder one too large; BAD=2 a
   quotient one too large; BAD=3 a quotient from a local routine that halves the dividend;
   BAD=4 one that also clears a word of RAM; BAD=5 the zero test inverted (0 for every
   divisor but zero); BAD=6 divides by the dividend; BAD=7 right, with a quotient from a
   local routine that subtracts the divisor until it can no more (a division no proof here
   follows, and that a few runs do not show wrong either); BAD=8 right, but it clears the
   word at the stack pointer it is called with (the caller's frame: a store a few runs do
   not show to be one of memory outside the stack). */
	.syntax unified
	.thumb
	.text
	.global udivmod_guarded
	.thumb_func
	.type udivmod_guarded, %function
udivmod_guarded:
	push	{r4, r5, r6, lr}
#if BAD == 8
	movs	r3, #0
	str	r3, [sp, #16]
#endif
	movs	r5, r0
	movs	r4, r1
	subs	r0, r1, #0
#if BAD == 5
	bne	1f
#else
	beq	1f
#endif
	movs	r0, r5
#if BAD == 6
	movs	r1, r5
#endif
#if BAD == 3
	bl	halve
#elif BAD == 7
	bl	slow
#else
	bl	__udivsi3
#endif
#if BAD == 2
	adds	r0, r0, #1
#endif
#if BAD == 4
	ldr	r2, =0x20000000
	movs	r3, #0
	str	r3, [r2]
#endif
	muls	r4, r0
	subs	r1, r5, r4
#if BAD == 1
	adds	r1, r1, #1
#endif
1:	pop	{r4, r5, r6, pc}
	.ltorg
	.size udivmod_guarded, . - udivmod_guarded
#if BAD == 3
	.thumb_func
	.type halve, %function
halve:
	lsrs	r0, r0, #1
	bx	lr
	.size halve, . - halve
#endif
#if BAD == 7
	.thumb_func
	.type slow, %function
slow:
	movs	r2, #0
2:	cmp	r0, r1
	blo	3f
	subs	r0, r0, r1
	adds	r2, r2, #1
	b	2b
3:	movs	r0, r2
	bx	lr
	.size slow, . - slow
#endif
