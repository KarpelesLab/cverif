/* GCC's code for weak_cases.c at -Os -fno-inline, for the Cortex-M3: see there.
 *
 * MUTANT 1: `uses_one` returns something else where the link leaves `first` undefined.
 * MUTANT 2: `runs_one` calls `second` without testing its address: the same bytes in
 *           every link, and a difference only where the link leaves `second` undefined.
 * MUTANT 3: `plain_max` returns the lesser. */
	.syntax unified
	.cpu cortex-m3
	.thumb
	.text
	.align	1
	.global	uses_one
	.thumb_func
	.type	uses_one, %function
uses_one:
	ldr	r3, .L4
	cbz	r3, .L2
	adds	r0, r0, #1
	bx	lr
.L2:
#if MUTANT == 1
	subs	r0, r0, #2
#else
	subs	r0, r0, #1
#endif
	bx	lr
.L5:
	.align	2
.L4:
	.word	first
	.size	uses_one, .-uses_one
	.align	1
	.global	uses_both
	.thumb_func
	.type	uses_both, %function
uses_both:
	ldr	r3, .L12
	add	r0, r0, r0, lsl #1
	cbz	r3, .L7
	adds	r0, r0, #16
.L7:
	ldr	r3, .L12+4
	cbnz	r3, .L6
	eor	r0, r0, #32
.L6:
	bx	lr
.L13:
	.align	2
.L12:
	.word	first
	.word	second
	.size	uses_both, .-uses_both
	.align	1
	.global	calls_one
	.thumb_func
	.type	calls_one, %function
calls_one:
	push	{r3, lr}
	adds	r0, r0, #5
	bl	uses_one
	lsls	r0, r0, #1
	pop	{r3, pc}
	.size	calls_one, .-calls_one
	.align	1
	.global	runs_one
	.thumb_func
	.type	runs_one, %function
runs_one:
	push	{r3, lr}
#if MUTANT == 2
	bl	second
	pop	{r3, pc}
#else
	ldr	r3, .L20
	cbz	r3, .L15
	bl	second
.L15:
	pop	{r3, pc}
.L21:
	.align	2
.L20:
	.word	second
#endif
	.size	runs_one, .-runs_one
	.align	1
	.global	via
	.thumb_func
	.type	via, %function
via:
	push	{r3, lr}
	mov	r3, r0
	mov	r0, r1
	blx	r3
	adds	r0, r0, #1
	pop	{r3, pc}
	.size	via, .-via
	.align	1
	.global	plain_sum
	.thumb_func
	.type	plain_sum, %function
plain_sum:
	mov	r2, r0
	add	r1, r1, r0
	movs	r0, #7
.L24:
	cmp	r2, r1
	bne	.L25
	bx	lr
.L25:
	lsrs	r3, r0, #5
	eor	r3, r3, r0, lsl #3
	ldrb	r0, [r2], #1
	eors	r0, r0, r3
	b	.L24
	.size	plain_sum, .-plain_sum
	.align	1
	.global	plain_max
	.thumb_func
	.type	plain_max, %function
plain_max:
	cmp	r0, r1
#if MUTANT == 3
	it	gt
	movgt	r0, r1
#else
	it	lt
	movlt	r0, r1
#endif
	bx	lr
	.size	plain_max, .-plain_max
	.align	1
	.global	plain_mix
	.thumb_func
	.type	plain_mix, %function
plain_mix:
	mov	r2, r1
	push	{r3, lr}
	uxtb	r1, r1
	mov	r3, r0
	uxtb	r0, r0
	bl	plain_max
	eors	r3, r3, r2
	add	r0, r0, r3
	pop	{r3, pc}
	.size	plain_mix, .-plain_mix
	.weak	second
	.weak	first
