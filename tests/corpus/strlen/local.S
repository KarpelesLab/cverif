@ The code of `local.c`: what arm-none-eabi-gcc 16.2.1 makes of it with -mthumb
@ -mcpu=cortex-m4 -O2, kept here so that the tests do not depend on the installed compiler
@ folding these calls (issue #238).  Each function builds a string in the first bytes of a
@ local array of eight and hands the array to a callee; the length, or the comparison, the
@ source takes of it in between is computed, and the bytes after the terminator are never
@ stored.  `l_kept` keeps its call of `strlen`.
@
@ BAD makes it the code of another program:
@   1  a byte the source stores is another one or is not stored (`l_len`: the digit one too
@      many; `l_later`: the byte stored after the length is taken; `l_cmp`: "oj"; `l_kept`:
@      the terminator one byte further), or the length is one too many (`l_pass`, `l_two`);
@   2  the terminator is not stored (`l_len`, `l_pass`, `l_two`), or the byte stored after
@      the length is taken is stored one byte lower (`l_later`).
@ STRAY stores where the source stores nothing:
@   1  before the first call given the array (`l_len`, `l_pass`): the bytes are
@      indeterminate in the source, and this is still its code;
@   2  between the two calls of `l_two`: the first callee may have stored there what the
@      second reads, and this is the code of another program.
#ifndef BAD
#define BAD 0
#endif
#ifndef STRAY
#define STRAY 0
#endif

	.syntax unified
	.cpu cortex-m4
	.arch armv7e-m
	.fpu softvfp
	@ The build attributes the compiler wrote (unaligned accesses are among them: 34).
	.eabi_attribute 20, 1
	.eabi_attribute 21, 1
	.eabi_attribute 23, 3
	.eabi_attribute 24, 1
	.eabi_attribute 25, 1
	.eabi_attribute 26, 1
	.eabi_attribute 30, 2
	.eabi_attribute 34, 1
	.eabi_attribute 18, 4
	.thumb
	.text

	.p2align 2
	.global	l_len
	.thumb_func
	.type	l_len, %function
l_len:
	push	{lr}
	ldr	r3, .L4
	umull	r2, r3, r3, r0
	lsrs	r3, r3, #3
	add	r3, r3, r3, lsl #2
	sub	sp, sp, #12
	sub	r0, r0, r3, lsl #1
#if BAD == 1
	add	r3, r0, #49
#else
	add	r3, r0, #48
#endif
	movs	r1, #102
	movs	r2, #0
	mov	r0, sp
	strb	r1, [sp]
	strb	r3, [sp, #1]
#if BAD != 2
	strb	r2, [sp, #2]
#endif
#if STRAY == 1
	strb	r1, [sp, #6]
#endif
	bl	use
	movs	r0, #2
	add	sp, sp, #12
	pop	{pc}
	.align	2
.L4:
	.word	-858993459
	.size	l_len, .-l_len

	.p2align 2
	.global	l_pass
	.thumb_func
	.type	l_pass, %function
l_pass:
	push	{lr}
	and	r3, r0, #7
	sub	sp, sp, #12
	mov	ip, #102
	adds	r3, r3, #48
	movs	r2, #0
#if BAD == 1
	movs	r1, #3
#else
	movs	r1, #2
#endif
	mov	r0, sp
	strb	ip, [sp]
	strb	r3, [sp, #1]
#if BAD != 2
	strb	r2, [sp, #2]
#endif
#if STRAY == 1
	strb	ip, [sp, #7]
#endif
	bl	use2
	add	sp, sp, #12
	pop	{pc}
	.size	l_pass, .-l_pass

	.p2align 2
	.global	l_two
	.thumb_func
	.type	l_two, %function
l_two:
	push	{lr}
	ldr	r3, .L10
	umull	r2, r3, r3, r0
	lsrs	r3, r3, #3
	add	r3, r3, r3, lsl #2
	sub	sp, sp, #12
	sub	r0, r0, r3, lsl #1
	add	r3, r0, #48
	movs	r1, #102
	movs	r2, #0
	mov	r0, sp
	strb	r1, [sp]
	strb	r3, [sp, #1]
#if BAD != 2
	strb	r2, [sp, #2]
#endif
	bl	use
#if STRAY == 2
	movs	r3, #1
	strb	r3, [sp, #6]
#endif
	mov	r0, sp
	bl	use
#if BAD == 1
	movs	r0, #3
#else
	movs	r0, #2
#endif
	add	sp, sp, #12
	pop	{pc}
	.align	2
.L10:
	.word	-858993459
	.size	l_two, .-l_two

	.p2align 2
	.global	l_later
	.thumb_func
	.type	l_later, %function
l_later:
	push	{lr}
	sub	sp, sp, #12
	mov	r3, r0
	movw	r1, #26470
	movs	r2, #0
	mov	r0, sp
	strh	r1, [sp]
	strb	r2, [sp, #2]
#if BAD == 2
	strb	r3, [sp, #4]
#elif BAD != 1
	strb	r3, [sp, #5]
#endif
	bl	use
	movs	r0, #2
	add	sp, sp, #12
	pop	{pc}
	.size	l_later, .-l_later

	.p2align 2
	.global	l_cmp
	.thumb_func
	.type	l_cmp, %function
l_cmp:
	push	{r4, lr}
#if BAD == 1
	movw	r3, #27247
#else
	movw	r3, #27503
#endif
	sub	sp, sp, #8
	and	r0, r3, #111
	movs	r2, #0
	subs	r4, r0, #111
	strh	r3, [sp]
	strb	r2, [sp, #2]
	bne	.L15
	ldrb	r0, [sp, #1]
	subs	r4, r0, #107
	it	eq
	uxtbeq	r4, r2
.L15:
	mov	r0, sp
	bl	use
	mov	r0, r4
	add	sp, sp, #8
	pop	{r4, pc}
	.size	l_cmp, .-l_cmp

	.p2align 2
	.global	l_kept
	.thumb_func
	.type	l_kept, %function
l_kept:
	push	{r4, lr}
	sub	sp, sp, #8
	ldrb	r2, [r0]
	strb	r2, [sp]
	movs	r3, #0
	mov	r0, sp
#if BAD == 1
	strb	r3, [sp, #2]
#else
	strb	r3, [sp, #1]
#endif
	bl	strlen
	mov	r4, r0
	mov	r0, sp
	bl	use
	mov	r0, r4
	add	sp, sp, #8
	pop	{r4, pc}
	.size	l_kept, .-l_kept
