/* Run-time routines that do not do what their names say (linked before the real ones).
   BAD=1: __aeabi_llsl loses the high word; BAD=2: __aeabi_uidiv returns the dividend;
   BAD=3: __gnu_thumb1_case_uqi clears a global as it dispatches; BAD=4: memcpy takes longer
   for zero bytes.  BAD=5 to 9: libgcc's unsigned division for ARMv6-M (lib1funcs.S, GCC 16)
   as it is (9), returning a quotient one too large for the divisor 7 (5), subtracting the
   divisor shifted by 4 at the step of shift 5 (6), dropping the last quotient bit (7), or
   comparing with the divisor at the wrong shift at the step of 10 (8).  BAD=10:
   __aeabi_fadd that is right where the second operand is a zero, and adds the bits as
   integers elsewhere.  BAD=11: __aeabi_fcmplt that compares the bits as signed integers, wrong
   for two negative values and for NaNs.  BAD=12: __popcountsi2 (libgcc's bit-parallel count)
   that keeps only three bits of each byte's count: wrong for 0xff in a byte.
   BAD=18 to 23: libgcc's bit-counting routines for ARMv6-M (GCC 16, -O2) with one change:
   __popcountsi2 whose first mask drops bit 0 of each pair (18), __paritysi2 with a wrong bit
   in its table (19), __clrsbsi2 that gives 32, not 31, for 0 and -1 (20), __ffsdi2 that adds
   32, not 33, for a set bit in the high word (21), __clrsbdi2 that takes a high word of -1
   for one of 0 (22), __ctzdi2 that adds 31, not 32, for a low word of zero (23).
   BAD=24, 25: newlib's memset for ARMv7-M that never returns for an unaligned destination
   (24), and as it is (25). */
	.syntax unified
	.thumb
	.text
#if BAD == 1
	.global __aeabi_llsl
	.thumb_func
	.type __aeabi_llsl, %function
__aeabi_llsl:
	lsls	r0, r0, r2
	movs	r1, #0
	bx	lr
	.size __aeabi_llsl, . - __aeabi_llsl
#endif
#if BAD == 2
	.global __aeabi_uidiv
	.thumb_func
	.type __aeabi_uidiv, %function
__aeabi_uidiv:
	bx	lr
	.size __aeabi_uidiv, . - __aeabi_uidiv
#endif
#if BAD == 3
/* libgcc's switch dispatcher, which also clears `g` on the way. */
	.global __gnu_thumb1_case_uqi
	.thumb_func
	.type __gnu_thumb1_case_uqi, %function
__gnu_thumb1_case_uqi:
	push	{r1, r2}
	ldr	r2, =g
	movs	r1, #0
	str	r1, [r2]
	mov	r1, lr
	lsrs	r1, r1, #1
	lsls	r1, r1, #1
	ldrb	r1, [r1, r0]
	lsls	r1, r1, #1
	add	lr, lr, r1
	pop	{r1, r2}
	bx	lr
	.ltorg
	.size __gnu_thumb1_case_uqi, . - __gnu_thumb1_case_uqi
#endif
#if BAD == 4
/* memcpy that copies what it should, taking longer for each zero byte: not constant time. */
	.global memcpy
	.thumb_func
	.type memcpy, %function
memcpy:
	push	{r4, lr}
	movs	r3, #0
1:	cmp	r3, r2
	beq	3f
	ldrb	r4, [r1, r3]
	cmp	r4, #0
	bne	2f
	nop
	nop
2:	strb	r4, [r0, r3]
	adds	r3, r3, #1
	b	1b
3:	pop	{r4, pc}
	.size memcpy, . - memcpy
#endif
#if BAD >= 5 && BAD <= 9
	.macro DoDiv n, m
	lsrs	r3, r0, #\n
	cmp	r3, r1
	bcc	1f
	lsls	r3, r1, #\m
	subs	r0, r0, r3
1:	adcs	r2, r2
	.endm
	.macro BranchToDiv n, label
	lsrs	r3, r0, #\n
	cmp	r3, r1
	bcc	\label
	.endm
	.global __aeabi_uidiv
	.global __udivsi3
	.thumb_func
	.type __aeabi_uidiv, %function
__udivsi3:
__aeabi_uidiv:
#if BAD == 5
	cmp	r1, #7
	bne	.Lgo
	push	{lr}
	bl	.Lgo
	adds	r0, r0, #1
	pop	{pc}
.Lgo:
#endif
	movs	r2, #0
	BranchToDiv 1, .Ldiv1
	BranchToDiv 4, .Ldiv4
	BranchToDiv 8, .Ldiv8
	BranchToDiv 12, .Ldiv12
	BranchToDiv 16, .Ldiv16
	movs	r2, #0xff
	lsls	r1, r1, #8
	rev	r2, r2
	lsrs	r3, r0, #16
	cmp	r3, r1
	bcc	2f
	asrs	r2, r2, #8
	lsls	r1, r1, #8
	beq	.Ldivbyzero
2:	lsrs	r3, r0, #12
	cmp	r3, r1
	bcc	.Ldiv12
	b	.Ldiv16
.Ldiv_loop:
	lsrs	r1, r1, #8
.Ldiv16:
	DoDiv	15, 15
	DoDiv	14, 14
	DoDiv	13, 13
	DoDiv	12, 12
.Ldiv12:
	DoDiv	11, 11
#if BAD == 8
	lsrs	r3, r0, #9
	cmp	r3, r1
	bcc	1f
	lsls	r3, r1, #10
	subs	r0, r0, r3
1:	adcs	r2, r2
#else
	DoDiv	10, 10
#endif
	DoDiv	9, 9
	DoDiv	8, 8
	bcs	.Ldiv_loop
.Ldiv8:
	DoDiv	7, 7
	DoDiv	6, 6
#if BAD == 6
	DoDiv	5, 4
#else
	DoDiv	5, 5
#endif
	DoDiv	4, 4
.Ldiv4:
	DoDiv	3, 3
	DoDiv	2, 2
	DoDiv	1, 1
.Ldiv1:
	subs	r1, r0, r1
	bcs	1f
	mov	r1, r0
1:
#if BAD == 7
	lsls	r2, r2, #1
#else
	adcs	r2, r2
#endif
	mov	r0, r2
	bx	lr
.Ldivbyzero:
	movs	r0, #0
	bx	lr
	.size __aeabi_uidiv, . - __aeabi_uidiv
#endif
#if BAD == 10
	.global __aeabi_fadd
	.thumb_func
	.type __aeabi_fadd, %function
__aeabi_fadd:
	lsls	r2, r1, #1
	bne	1f
	bx	lr
1:	adds	r0, r0, r1
	bx	lr
	.size __aeabi_fadd, . - __aeabi_fadd
#endif
#if BAD == 11
	.global __aeabi_fcmplt
	.thumb_func
	.type __aeabi_fcmplt, %function
__aeabi_fcmplt:
	cmp	r0, r1
	blt	1f
	movs	r0, #0
	bx	lr
1:	movs	r0, #1
	bx	lr
	.size __aeabi_fcmplt, . - __aeabi_fcmplt
#endif
#if BAD == 12
	.global __popcountsi2
	.thumb_func
	.type __popcountsi2, %function
__popcountsi2:
	lsrs	r1, r0, #1
	ldr	r2, =0x55555555
	ands	r1, r2
	subs	r0, r0, r1
	ldr	r2, =0x33333333
	lsrs	r1, r0, #2
	ands	r0, r2
	ands	r1, r2
	adds	r0, r0, r1
	lsrs	r1, r0, #4
	adds	r0, r0, r1
	ldr	r2, =0x07070707
	ands	r0, r2
	lsls	r1, r0, #8
	adds	r0, r0, r1
	lsls	r1, r0, #16
	adds	r0, r0, r1
	lsrs	r0, r0, #24
	bx	lr
	.ltorg
	.size __popcountsi2, . - __popcountsi2
#endif
#if BAD == 18
	.global __popcountsi2
	.thumb_func
	.type __popcountsi2, %function
__popcountsi2:
	ldr	r2, =0x55555554
	lsrs	r3, r0, #1
	ands	r3, r2
	subs	r0, r0, r3
	movs	r2, r0
	ldr	r3, =0x33333333
	lsrs	r0, r0, #2
	ands	r0, r3
	ands	r2, r3
	adds	r2, r2, r0
	lsrs	r3, r2, #4
	adds	r3, r3, r2
	ldr	r2, =0x0f0f0f0f
	ands	r3, r2
	lsls	r0, r3, #8
	adds	r0, r0, r3
	lsls	r3, r0, #16
	adds	r0, r0, r3
	lsrs	r0, r0, #24
	bx	lr
	.ltorg
	.size __popcountsi2, . - __popcountsi2
#endif
#if BAD == 19
	.global __paritysi2
	.thumb_func
	.type __paritysi2, %function
__paritysi2:
	movs	r2, #15
	lsrs	r3, r0, #16
	eors	r3, r0
	lsrs	r0, r3, #8
	eors	r0, r3
	lsrs	r3, r0, #4
	eors	r3, r0
	ands	r2, r3
	ldr	r3, =0x6997
	movs	r0, #1
	asrs	r3, r2
	ands	r0, r3
	bx	lr
	.ltorg
	.size __paritysi2, . - __paritysi2
#endif
#if BAD == 20
	.global __clrsbsi2
	.thumb_func
	.type __clrsbsi2, %function
__clrsbsi2:
	push	{r4, lr}
	asrs	r3, r0, #31
	cmp	r0, r3
	beq	2f
	eors	r0, r3
	bl	__clzsi2
	subs	r0, #1
1:	pop	{r4, pc}
2:	movs	r0, #32
	b	1b
	.size __clrsbsi2, . - __clrsbsi2
#endif
#if BAD == 21
	.global __ffsdi2
	.thumb_func
	.type __ffsdi2, %function
__ffsdi2:
	push	{r4, lr}
	movs	r4, #1
	cmp	r0, #0
	bne	1f
	subs	r0, r1, #0
	beq	2f
	movs	r4, #32
1:	bl	__ctzsi2
	adds	r0, r0, r4
2:	pop	{r4, pc}
	.size __ffsdi2, . - __ffsdi2
#endif
#if BAD == 22
	.global __clrsbdi2
	.thumb_func
	.type __clrsbdi2, %function
__clrsbdi2:
	push	{r4, lr}
	cmp	r1, #0
	bne	3f
4:	movs	r1, r0
	movs	r0, #63
	cmp	r1, #0
	bne	6f
1:	pop	{r4, pc}
3:	adds	r3, r1, #1
	beq	4b
	movs	r4, #0
	asrs	r0, r1, #31
	eors	r1, r0
5:	movs	r0, r1
	bl	__clzsi2
	adds	r0, r0, r4
	subs	r0, #1
	b	1b
6:	movs	r4, #32
	b	5b
	.size __clrsbdi2, . - __clrsbdi2
#endif
#if BAD == 23
	.global __ctzdi2
	.thumb_func
	.type __ctzdi2, %function
__ctzdi2:
	push	{r4, lr}
	movs	r4, #0
	cmp	r0, #0
	bne	1f
	movs	r0, r1
	adds	r4, #31
1:	bl	__ctzsi2
	adds	r0, r4, r0
	pop	{r4, pc}
	.size __ctzdi2, . - __ctzdi2
#endif
#if BAD == 24 || BAD == 25
/* newlib's memset for ARMv7-M (newlib 4.6, Ubuntu's libnewlib-arm-none-eabi 4.6.0.20260123:
   memset.c at -Os), as it is (25), or with the first byte store not moving its pointer (24):
   where the destination is not word-aligned the head loop then stores the same byte for ever,
   compares the same pointer with the end, and never returns. */
	.global memset
	.thumb_func
	.type memset, %function
memset:
	lsls	r3, r0, #30
	push	{r4, r5, lr}
	beq	9f
	mov	ip, r0
	adds	r4, r0, r2
	b	2f
1:	mov	r3, ip
#if BAD == 24
	strb	r1, [r3], #0
#else
	strb	r1, [r3], #1
#endif
	lsls	r5, r3, #30
	beq	3f
	mov	ip, r3
2:	cmp	ip, r4
	bne	1b
4:	pop	{r4, r5, pc}
3:	subs	r2, #1
	add	r2, r0
	sub	r2, r2, ip
5:	cmp	r2, #3
	bls	7f
	uxtb	r4, r1
	add	r4, r4, r4, lsl #8
	cmp	r2, #15
	add	r4, r4, r4, lsl #16
	bls	11f
	sub	ip, r2, #16
	bic	ip, ip, #15
	add	r5, r3, #16
	add	ip, r5
6:	strd	r4, r4, [r3]
	strd	r4, r4, [r3, #8]
	adds	r3, #16
	cmp	r3, ip
	bne	6b
	tst	r2, #12
	and	lr, r2, #15
	beq	10f
12:	mov	r2, r3
	bic	ip, lr, #3
	add	ip, r3
	sub	r5, lr, #4
13:	str	r4, [r2], #4
	cmp	r2, ip
	bne	13b
	bic	r4, r5, #3
	adds	r3, #4
	and	r2, lr, #3
	add	r3, r4
7:	cmp	r2, #0
	beq	4b
	uxtb	r1, r1
	add	r2, r3
8:	strb	r1, [r3], #1
	cmp	r3, r2
	bne	8b
	pop	{r4, r5, pc}
10:	mov	r2, lr
	b	7b
9:	mov	r3, r0
	b	5b
11:	mov	lr, r2
	b	12b
	.size memset, . - memset
#endif
