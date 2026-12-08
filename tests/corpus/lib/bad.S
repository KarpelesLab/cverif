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
   that keeps only three bits of each byte's count: wrong for 0xff in a byte. */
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
