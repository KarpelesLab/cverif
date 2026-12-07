/* GCC 16's code for idiom.c (-mcpu=cortex-m0plus -O2): the length loops are calls of
   strlen after the first byte is tested, the fills calls of memset.
   BAD=1: USBD_GetString's strlen is of the string's first byte again; 3: fill's memset sets
   one byte more; 4: fill's memset stores zero; 5: zero_words's memset sets half the bytes;
   6: count calls strlen of the second byte without testing the first. */
	.cpu cortex-m0plus
	.arch armv6s-m
	.fpu softvfp
	.text
	.align	1
	.p2align 2,,3
	.global	USBD_GetString
	.syntax unified
	.code	16
	.thumb_func
	.type	USBD_GetString, %function
USBD_GetString:
	push	{r4, r5, r6, lr}
	movs	r4, r0
	movs	r5, r1
	movs	r6, r2
	cmp	r0, #0
	beq	.L1
	ldrb	r3, [r0]
	cmp	r3, #0
	beq	.L5
#if BAD != 1
	adds	r0, r0, #1
#endif
	bl	strlen
	adds	r0, r0, #1
	uxtb	r3, r0
	adds	r3, r3, #1
	lsls	r3, r3, #1
	movs	r2, r3
.L3:
	strh	r3, [r6]
	movs	r3, #3
	strb	r2, [r5]
	strb	r3, [r5, #1]
	ldrb	r2, [r4]
	cmp	r2, #0
	beq	.L1
	movs	r1, #0
	subs	r3, r3, #1
.L4:
	strb	r2, [r5, r3]
	adds	r2, r3, #1
	uxtb	r2, r2
	adds	r4, r4, #1
	strb	r1, [r5, r2]
	ldrb	r2, [r4]
	adds	r3, r3, #2
	uxtb	r3, r3
	cmp	r2, #0
	bne	.L4
.L1:
	pop	{r4, r5, r6, pc}
.L5:
	movs	r2, #2
	movs	r3, #2
	b	.L3
	.size	USBD_GetString, .-USBD_GetString
	.align	1
	.p2align 2,,3
	.global	count
	.syntax unified
	.code	16
	.thumb_func
	.type	count, %function
count:
	push	{r4, lr}
	ldrb	r3, [r0]
	cmp	r3, #0
#if BAD != 6
	beq	.L16
#endif
	adds	r0, r0, #1
	bl	strlen
	adds	r0, r0, #1
.L14:
	pop	{r4, pc}
.L16:
	movs	r0, #0
	b	.L14
	.size	count, .-count
	.align	1
	.p2align 2,,3
	.global	span
	.syntax unified
	.code	16
	.thumb_func
	.type	span, %function
span:
	ldrb	r3, [r0]
	cmp	r3, #0
	beq	.L20
	movs	r3, r0
.L19:
	ldrb	r2, [r3, #1]
	adds	r3, r3, #1
	cmp	r2, #0
	bne	.L19
	subs	r0, r3, r0
.L17:
	bx	lr
.L20:
	movs	r0, #0
	b	.L17
	.size	span, .-span
	.align	1
	.p2align 2,,3
	.global	fill
	.syntax unified
	.code	16
	.thumb_func
	.type	fill, %function
fill:
	movs	r3, r2
	push	{r4, lr}
	cmp	r1, #0
	beq	.L22
	movs	r2, r1
#if BAD == 3
	adds	r2, r2, #1
#endif
#if BAD == 4
	movs	r1, #0
#else
	movs	r1, r3
#endif
	bl	memset
.L22:
	pop	{r4, pc}
	.size	fill, .-fill
	.align	1
	.p2align 2,,3
	.global	zero_words
	.syntax unified
	.code	16
	.thumb_func
	.type	zero_words, %function
zero_words:
	push	{r4, lr}
	cmp	r1, r2
	bge	.L27
	subs	r2, r2, r1
	lsls	r1, r1, #2
	adds	r0, r0, r1
#if BAD == 5
	lsls	r2, r2, #1
#else
	lsls	r2, r2, #2
#endif
	movs	r1, #0
	bl	memset
.L27:
	pop	{r4, pc}
	.size	zero_words, .-zero_words
