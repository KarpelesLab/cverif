	.cpu cortex-m3
	.arch armv7-m
	.fpu softvfp
	.text
	.align	1
	.global	draw
	.syntax unified
	.thumb
	.thumb_func
	.type	draw, %function
draw:
	push	{r4, r5, r6, r7, r8, lr}
	ldr	r7, [r0, #8]
	mov	r6, r0
	subs	r3, r7, #1
	cmp	r3, #27
	bhi	.L1
	ldr	r8, [r0, #4]
	cmp	r7, r8
	bls	.L1
	ldrb	r4, [r0, #12]
	cmp	r4, r7
	bcs	.L1
	cmp	r4, r8
	it	cc
	movcc	r4, r8
	ldr	r2, [r0]
.L4:
	lsr	r3, r2, r4
	lsls	r0, r3, #31
	bpl	.L5
	mov	r5, r4
	strb	r4, [r6, #12]
	adds	r3, r6, r4
	movs	r0, #20
	ldrb	r1, [r3, #13]
	bl	render
	ldr	r2, [r6]
.L7:
	adds	r5, r5, #1
	cmp	r7, r5
	it	eq
	moveq	r5, r8
	lsr	r3, r2, r5
	lsls	r1, r3, #31
	bpl	.L7
	cmp	r4, r5
	beq	.L8
	adds	r3, r6, r5
	movs	r0, #30
	ldrb	r1, [r3, #13]
	bl	render
.L8:
	ldr	r2, [r6]
.L10:
	cmp	r4, r8
	it	eq
	moveq	r4, r7
	subs	r4, r4, #1
	lsr	r3, r2, r4
	lsls	r3, r3, #31
	bpl	.L10
	cmp	r5, r4
	beq	.L1
	adds	r0, r6, r4
	ldrb	r1, [r0, #13]
	pop	{r4, r5, r6, r7, r8, lr}
	movs	r0, #10
	b	render
.L5:
	adds	r4, r4, #1
	cmp	r7, r4
	it	eq
	moveq	r4, r8
	b	.L4
.L1:
	pop	{r4, r5, r6, r7, r8, pc}
	.size	draw, .-draw
	.ident	"GCC: (Gentoo 16.2.1_p20260926 p1) 16.2.1 20260926"
