/* GCC 16's code for idiom.c (-mcpu=cortex-m33 -Os): `USBD_GetLen` inlined into
   `USBD_GetString` and the loop of `count` are calls of strlen.
   BAD=1: USBD_GetString's strlen is of the byte after the string's start; BAD=2: count's
   strlen likewise. */
	.cpu cortex-m33
	.arch armv8-m.main
	.fpu softvfp
	.arch_extension dsp
	.text
	.align	1
	.global	USBD_GetString
	.syntax unified
	.thumb
	.thumb_func
	.type	USBD_GetString, %function
USBD_GetString:
	push	{r4, r5, r6, lr}
	mov	r5, r1
	mov	r6, r2
	cbz	r0, .L1
	subs	r4, r0, #1
#if BAD == 1
	adds	r0, r0, #1
#endif
	bl	strlen
	uxtb	r3, r0
	adds	r3, r3, #1
	lsls	r3, r3, #1
	strh	r3, [r6]
	strb	r3, [r5]
	movs	r3, #3
	movs	r1, #0
	strb	r3, [r5, #1]
	movs	r3, #2
.L3:
	ldrb	r2, [r4, #1]!
	cbnz	r2, .L4
.L1:
	pop	{r4, r5, r6, pc}
.L4:
	strb	r2, [r5, r3]
	adds	r2, r3, #1
	uxtb	r2, r2
	adds	r3, r3, #2
	strb	r1, [r5, r2]
	uxtb	r3, r3
	b	.L3
	.size	USBD_GetString, .-USBD_GetString
	.align	1
	.global	count
	.syntax unified
	.thumb
	.thumb_func
	.type	count, %function
count:
#if BAD == 2
	adds	r0, r0, #1
#endif
	b	strlen
	.size	count, .-count
	.align	1
	.global	span
	.syntax unified
	.thumb
	.thumb_func
	.type	span, %function
span:
	mov	r3, r0
.L10:
	mov	r2, r3
	ldrb	r1, [r2]
	adds	r3, r3, #1
	cmp	r1, #0
	bne	.L10
	subs	r0, r2, r0
	bx	lr
	.size	span, .-span
	.align	1
	.global	fill
	.syntax unified
	.thumb
	.thumb_func
	.type	fill, %function
fill:
	add	r1, r1, r0
.L13:
	cmp	r0, r1
	bne	.L14
	bx	lr
.L14:
	strb	r2, [r0], #1
	b	.L13
	.size	fill, .-fill
	.align	1
	.global	zero_words
	.syntax unified
	.thumb
	.thumb_func
	.type	zero_words, %function
zero_words:
	movs	r3, #0
.L16:
	cmp	r1, r2
	blt	.L17
	bx	lr
.L17:
	str	r3, [r0, r1, lsl #2]
	adds	r1, r1, #1
	b	.L16
	.size	zero_words, .-zero_words
