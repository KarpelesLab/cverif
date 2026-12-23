@ The code of `nlen.c`: what arm-none-eabi-gcc 16.2.1 makes of it with -mthumb
@ -mcpu=cortex-m4 -O2, kept here so that the tests do not depend on the installed compiler
@ folding these calls (issue #238).  Where the stores before `strnlen(out, n)` give the
@ result, the code returns it and makes no call: the bound where the bytes below it are not
@ null, the length where the terminator is below the bound, the least of the two for a bound
@ that is not a constant.  `n_open`, `n_maybe` and `n_bound` keep the call, the last without
@ the test of its result that the bytes stored decide.
@
@ BAD makes it the code of another program:
@   1  every result returned is one too many (`n_var` is the least of its bound and 3);
@      `n_open` returns 3 and `n_maybe` 2 without a call, `n_cmp` returns 1;
@   2  every result returned is one too few (`n_var` is the least of its bound and 1);
@      `n_open` returns 5 and `n_maybe` 1 without a call.
#ifndef BAD
#define BAD 0
#endif
#if BAD == 1
#define LEN(n) ((n) + 1)
#elif BAD == 2
#define LEN(n) ((n) - 1)
#else
#define LEN(n) (n)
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
	.global	n_below
	.thumb_func
	.type	n_below, %function
n_below:
	movw	r2, #26470
	movs	r3, #104
	strh	r2, [r0]
	strb	r3, [r0, #2]
	movs	r0, #LEN(2)
	bx	lr
	.size	n_below, .-n_below

	.p2align 2
	.global	n_term
	.thumb_func
	.type	n_term, %function
n_term:
	and	r1, r1, #7
	movs	r2, #102
	adds	r1, r1, #48
	movs	r3, #0
	strb	r2, [r0]
	strb	r1, [r0, #1]
	strb	r3, [r0, #2]
	movs	r0, #LEN(2)
	bx	lr
	.size	n_term, .-n_term

	.p2align 2
	.global	n_equal
	.thumb_func
	.type	n_equal, %function
n_equal:
	movw	r2, #26470
	movs	r3, #104
	strh	r2, [r0]
	strb	r3, [r0, #2]
	movs	r0, #LEN(3)
	bx	lr
	.size	n_equal, .-n_equal

	.p2align 2
	.global	n_open
	.thumb_func
	.type	n_open, %function
n_open:
	movw	r2, #26470
	movs	r3, #104
	strh	r2, [r0]
	strb	r3, [r0, #2]
#if BAD == 1
	movs	r0, #3
	bx	lr
#elif BAD == 2
	movs	r0, #5
	bx	lr
#else
	movs	r1, #5
	b	strnlen
#endif
	.size	n_open, .-n_open

	.p2align 2
	.global	n_maybe
	.thumb_func
	.type	n_maybe, %function
n_maybe:
	movs	r2, #102
	movs	r3, #104
	strb	r1, [r0, #1]
	strb	r2, [r0]
	strb	r3, [r0, #2]
#if BAD
	movs	r0, #(3 - BAD)
	bx	lr
#else
	movs	r1, #2
	b	strnlen
#endif
	.size	n_maybe, .-n_maybe

	.p2align 2
	.global	n_cmp
	.thumb_func
	.type	n_cmp, %function
n_cmp:
	movw	r3, #26470
	strh	r3, [r0]
#if BAD == 1
	movs	r0, #1
#else
	movs	r0, #0
#endif
	bx	lr
	.size	n_cmp, .-n_cmp

	.p2align 2
	.global	n_var
	.thumb_func
	.type	n_var, %function
n_var:
	cmp	r1, #LEN(2)
	movw	r2, #26470
	mov	r3, #0
	it	cs
	movcs	r1, #LEN(2)
	strh	r2, [r0]
	strb	r3, [r0, #2]
	mov	r0, r1
	bx	lr
	.size	n_var, .-n_var

	.p2align 2
	.global	n_above
	.thumb_func
	.type	n_above, %function
n_above:
	cmp	r1, #2
	movw	r2, #26470
	mov	r3, #0
	strh	r2, [r0]
	strb	r3, [r0, #2]
	ite	ls
	movls	r0, #9
	movhi	r0, #LEN(2)
	bx	lr
	.size	n_above, .-n_above

	.section	.rodata.str1.4,"aMS",%progbits,1
	.align	2
.LC0:
	.ascii	"abcdef\000"
	.text
	.p2align 2
	.global	n_copied
	.thumb_func
	.type	n_copied, %function
n_copied:
	ldr	r2, 1f
	mov	r3, r0
	ldrh	r1, [r2, #4]
	ldr	r0, [r2]
	ldrb	r2, [r2, #6]
	str	r0, [r3]
	strh	r1, [r3, #4]
	strb	r2, [r3, #6]
	movs	r0, #LEN(4)
	bx	lr
	.align	2
1:	.word	.LC0
	.size	n_copied, .-n_copied

	.p2align 2
	.global	n_bound
	.thumb_func
	.type	n_bound, %function
n_bound:
	and	r1, r1, #7
	adds	r1, r1, #48
	movs	r3, #102
	strb	r1, [r0, #1]
	strb	r3, [r0]
	movs	r1, #6
	b	strnlen
	.size	n_bound, .-n_bound
