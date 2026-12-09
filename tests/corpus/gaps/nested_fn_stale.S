/* `fill` of nested_fn_apart.c as GCC 14 builds it for Cortex-M0 at -Os (with -DPLAIN):
 * `put.0.isra.0`, kept apart, saves r4 (the frame address, sp) below the stack pointer of
 * the loop head, where it is left when the call returns.  `MUTANT` 1 reads that frame
 * address back from there after the call and stores through it, over `pbuffer`. */
	.cpu cortex-m0
	.arch armv6s-m
	.fpu softvfp
	.eabi_attribute 20, 1
	.eabi_attribute 21, 1
	.eabi_attribute 23, 3
	.eabi_attribute 24, 1
	.eabi_attribute 25, 1
	.eabi_attribute 26, 1
	.eabi_attribute 30, 4
	.eabi_attribute 34, 0
	.eabi_attribute 18, 4
	.text
	.align	1
	.syntax unified
	.code	16
	.thumb_func
	.type	put.0.isra.0, %function
put.0.isra.0:
	mov	r3, ip
	ldr	r1, [r3, #8]
	ldr	r2, [r3, #4]
	push	{r4, lr}
	subs	r2, r1, r2
	ldr	r4, [r3]
	adds	r2, r2, #1
	cmp	r2, r4
	bcs	.L4
	adds	r2, r1, #1
	str	r2, [r3, #8]
	movs	r2, #0
	strb	r0, [r1]
	ldr	r3, [r3, #8]
	strb	r2, [r3]
.L4:
	pop	{r4, pc}
	.size	put.0.isra.0, .-put.0.isra.0
	.align	1
	.global	fill
	.syntax unified
	.code	16
	.thumb_func
	.type	fill, %function
fill:
	push	{r0, r1, r2, r3, r4, r5, r6, lr}
	movs	r5, r2
	movs	r3, r0
	str	r1, [sp]
.L7:
	ldrb	r6, [r5]
	cmp	r6, #0
	bne	.L9
	subs	r0, r3, r0
	add	sp, sp, #16
	pop	{r4, r5, r6, pc}
.L9:
	mov	r4, sp
	cmp	r6, #37
	bne	.L8
	str	r0, [sp, #4]
	mov	ip, sp
	movs	r0, r6
	str	r3, [sp, #8]
	bl	put.0.isra.0
	ldr	r0, [sp, #4]
	ldr	r3, [sp, #8]
.L8:
	str	r0, [r4, #4]
	mov	ip, r4
	movs	r0, r6
	str	r3, [r4, #8]
	adds	r5, r5, #1
	bl	put.0.isra.0
#if MUTANT == 1
	sub	sp, sp, #8
	ldr	r2, [sp]
	add	sp, sp, #8
	str	r5, [r2, #8]
#endif
	ldr	r0, [r4, #4]
	ldr	r3, [r4, #8]
	b	.L7
	.size	fill, .-fill
