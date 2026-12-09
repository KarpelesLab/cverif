/* Rust's compiler_builtins as rustc nightly builds it for thumbv7em-none-eabi with frame
 * pointers at opt-level "z" (#135: the Trezor Safe 3 bootloader): each C name is a 12-byte
 * weak wrapper that tail-jumps to the mangled routine holding the loop.  The routines are
 * the compiler's code: memset aligns the destination a byte at a time, widens the fill byte
 * to a word in a loop (8 bits, then 16), stores words, then the tail a byte at a time;
 * memcmp compares a byte at a time.
 * MUTANT 1: memset's widening starts at 16 bits (bytes 1 and 3 of each word are left 0);
 * MUTANT 2: memcmp returns the difference of the wrong operands' order. */
	.syntax unified
	.cpu cortex-m4
	.thumb
	.text

	.weak memset
	.type memset, %function
	.thumb_func
memset:
	push	{r7, lr}
	mov	r7, sp
	ldmia.w	sp!, {r7, lr}
	b.w	_RNvNtCs_17compiler_builtins3mem6memset
	.size memset, .-memset

	.weak memcmp
	.type memcmp, %function
	.thumb_func
memcmp:
	push	{r7, lr}
	mov	r7, sp
	ldmia.w	sp!, {r7, lr}
	b.w	_RNvNtCs_17compiler_builtins3mem6memcmp
	.size memcmp, .-memcmp

	.global _RNvNtCs_17compiler_builtins3mem6memcmp
	.type _RNvNtCs_17compiler_builtins3mem6memcmp, %function
	.thumb_func
_RNvNtCs_17compiler_builtins3mem6memcmp:
	push	{r4, r6, r7, lr}
	add	r7, sp, #8
1:	cbz	r2, 2f
	ldrb.w	r3, [r1], #1
	subs	r2, #1
	ldrb.w	r4, [r0], #1
	cmp	r4, r3
	beq.n	1b
#if MUTANT == 2
	subs	r0, r3, r4
#else
	subs	r0, r4, r3
#endif
	pop	{r4, r6, r7, pc}
2:	movs	r0, #0
	pop	{r4, r6, r7, pc}
	.size _RNvNtCs_17compiler_builtins3mem6memcmp, .-_RNvNtCs_17compiler_builtins3mem6memcmp

	.global _RNvNtCs_17compiler_builtins3mem6memset
	.type _RNvNtCs_17compiler_builtins3mem6memset, %function
	.thumb_func
_RNvNtCs_17compiler_builtins3mem6memset:
	push	{r4, r5, r6, r7, lr}
	add	r7, sp, #12
	str.w	fp, [sp, #-4]!
	cmp	r2, #16
	bcc.n	3f
	negs	r3, r0
	mov	r4, r0
	and.w	ip, r3, #3
	add.w	r3, r0, ip
1:	cmp	r4, r3
	bcs.n	2f
	strb.w	r1, [r4], #1
	b.n	1b
3:	mov	r5, r0
	b.n	6f
2:	uxtb	r4, r1
#if MUTANT == 1
	movs	r6, #16
#else
	movs	r6, #8
#endif
4:	cmp	r6, #32
	bcs.n	5f
	lsl.w	r5, r4, r6
	lsls	r6, r6, #1
	orrs	r4, r5
	b.n	4b
5:	sub.w	r2, r2, ip
	bic.w	r5, r2, #3
	add	r5, r3
7:	cmp	r3, r5
	bcs.n	8f
	stmia	r3!, {r4}
	b.n	7b
8:	and.w	r2, r2, #3
6:	add	r2, r5
9:	cmp	r5, r2
	bcs.n	10f
	strb.w	r1, [r5], #1
	b.n	9b
10:	ldr.w	fp, [sp], #4
	pop	{r4, r5, r6, r7, pc}
	.size _RNvNtCs_17compiler_builtins3mem6memset, .-_RNvNtCs_17compiler_builtins3mem6memset
