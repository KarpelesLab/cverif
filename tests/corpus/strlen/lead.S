@ The code of `lead.c`: what arm-none-eabi-gcc 16.2.1 makes of it with -mthumb
@ -mcpu=cortex-m4 -O2, kept here so that the tests do not depend on the installed compiler
@ folding these calls (issue #238).  Where the stores before `strlen(out)` give bytes that
@ are not null and the terminator after them, the code returns the length and makes no call;
@ `maybe`, `cond`, `open`, `off1`, `off2` and `offm` keep the call, and so does `bound`,
@ without the test of its result that the bytes stored decide.
@
@ BAD makes it the code of another program:
@   1  every length returned is one too many; `maybe`, `cond` and `open` return 2 without a
@      call, `below` returns 1;
@   2  every length returned is one too few; `maybe`, `cond` and `open` return 1 without a
@      call.
@ OFF replaces the call of `off1`, `off2` and `offm` by one after the bytes stored, which no
@ compiler made (written by hand), k being the number of bytes stored:
@   1  strlen(out + k) + k: the same value where the bytes stored are not null, which the
@      second of `offm` may be;
@   2  strlen(out + k) + k + 1;
@   3  strlen(out + k) + k - 1;
@   4  strlen(out + k + 1) + k + 1: one byte further than the bytes stored.
#ifndef BAD
#define BAD 0
#endif
#ifndef OFF
#define OFF 0
#endif
#if BAD == 1
#define LEN(n) ((n) + 1)
#elif BAD == 2
#define LEN(n) ((n) - 1)
#else
#define LEN(n) (n)
#endif
#if OFF == 2
#define AT(k) (k)
#define ADD(k) ((k) + 1)
#elif OFF == 3
#define AT(k) (k)
#define ADD(k) ((k) - 1)
#elif OFF == 4
#define AT(k) ((k) + 1)
#define ADD(k) ((k) + 1)
#else
#define AT(k) (k)
#define ADD(k) (k)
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
	.global	tag
	.thumb_func
	.type	tag, %function
tag:
	cbz	r0, 1f
	cmp	r1, #3
	bhi	2f
1:	movs	r0, #0
	bx	lr
2:	push	{r3, r4, r5, lr}
	mov	r5, r2
	mov	r2, r1
	movs	r1, #0
	mov	r4, r0
	bl	memset
	ldr	r3, 3f
	umull	r2, r3, r3, r5
	lsrs	r3, r3, #3
	add	r3, r3, r3, lsl #2
	sub	r2, r5, r3, lsl #1
	movs	r1, #102
	adds	r2, r2, #48
	movs	r3, #0
	strb	r1, [r4]
	strb	r2, [r4, #1]
	strb	r3, [r4, #2]
	movs	r0, #LEN(2)
	pop	{r3, r4, r5, pc}
	.align	2
3:	.word	0xcccccccd
	.size	tag, .-tag

	.p2align 2
	.global	one
	.thumb_func
	.type	one, %function
one:
	and	r1, r1, #7
	adds	r1, r1, #48
	movs	r3, #0
	strb	r1, [r0]
	strb	r3, [r0, #1]
	movs	r0, #LEN(1)
	bx	lr
	.size	one, .-one

	.p2align 2
	.global	three
	.thumb_func
	.type	three, %function
three:
	and	r2, r1, #3
	lsrs	r3, r1, #29
	ubfx	r1, r1, #8, #4
	adds	r2, r2, #97
	adds	r3, r3, #48
	adds	r1, r1, #65
	mov	ip, #0
	strb	r2, [r0]
	strb	r3, [r0, #1]
	strb	r1, [r0, #2]
	strb	ip, [r0, #3]
	movs	r0, #LEN(3)
	bx	lr
	.size	three, .-three

	.p2align 2
	.global	maybe
	.thumb_func
	.type	maybe, %function
maybe:
	movs	r2, #102
	movs	r3, #0
	strb	r2, [r0]
	strb	r1, [r0, #1]
	strb	r3, [r0, #2]
#if BAD
	movs	r0, #(3 - BAD)
	bx	lr
#else
	b	strlen
#endif
	.size	maybe, .-maybe

	.p2align 2
	.global	cond
	.thumb_func
	.type	cond, %function
cond:
	cmp	r1, #0
	it	eq
	moveq	r2, #0
	mov	r1, #102
	it	ne
	movne	r2, #103
	movs	r3, #0
	strb	r1, [r0]
	strb	r2, [r0, #1]
	strb	r3, [r0, #2]
#if BAD
	movs	r0, #(3 - BAD)
	bx	lr
#else
	b	strlen
#endif
	.size	cond, .-cond

	.p2align 2
	.global	open
	.thumb_func
	.type	open, %function
open:
	and	r1, r1, #7
	movs	r3, #102
	adds	r1, r1, #48
	strb	r3, [r0]
	strb	r1, [r0, #1]
#if BAD
	movs	r0, #(3 - BAD)
	bx	lr
#else
	b	strlen
#endif
	.size	open, .-open

	.p2align 2
	.global	below
	.thumb_func
	.type	below, %function
below:
	movw	r3, #26470
	strh	r3, [r0]
#if BAD == 1
	movs	r0, #1
#else
	movs	r0, #0
#endif
	bx	lr
	.size	below, .-below

	.p2align 2
	.global	cut
	.thumb_func
	.type	cut, %function
cut:
	ldr	r3, 1f
	str	r3, [r0]
	movs	r0, #LEN(1)
	bx	lr
	.align	2
1:	.word	0x00630061
	.size	cut, .-cut

	.section	.rodata.str1.4,"aMS",%progbits,1
	.align	2
.LC0:
	.ascii	"0123456789012345678901234567890123456789\000"
	.text
	.p2align 2
	.global	copied
	.thumb_func
	.type	copied, %function
copied:
	push	{r4, r5, lr}
	ldr	lr, 2f
	mov	ip, r0
	add	r5, lr, #32
1:	mov	r4, lr
	ldmia	r4!, {r0, r1, r2, r3}
	cmp	r4, r5
	add	ip, ip, #16
	add	lr, lr, #16
	str	r0, [ip, #-16]
	str	r1, [ip, #-12]
	str	r2, [ip, #-8]
	str	r3, [ip, #-4]
	bne	1b
	ldmia	lr!, {r0, r1}
	ldrb	r3, [lr]
	str	r0, [ip]
	str	r1, [ip, #4]
	strb	r3, [ip, #8]
	movs	r0, #LEN(40)
	pop	{r4, r5, pc}
	.align	2
2:	.word	.LC0
	.size	copied, .-copied

	.section	.rodata.str1.4
	.align	2
.LC1:
	.ascii	"abc\000"
	.text
	.p2align 2
	.global	bytes
	.thumb_func
	.type	bytes, %function
bytes:
	ldr	r2, 1f
	mov	r3, r0
	ldr	r0, [r2]
	str	r0, [r3]
	movs	r0, #LEN(3)
	bx	lr
	.align	2
1:	.word	.LC1
	.size	bytes, .-bytes

	.p2align 2
	.global	constant
	.thumb_func
	.type	constant, %function
constant:
	movs	r0, #LEN(6)
	bx	lr
	.size	constant, .-constant

	.p2align 2
	.global	off1
	.thumb_func
	.type	off1, %function
off1:
	movs	r3, #102
	strb	r3, [r0]
#if OFF
	push	{r4, lr}
	adds	r0, r0, #AT(1)
	bl	strlen
	adds	r0, r0, #ADD(1)
	pop	{r4, pc}
#else
	b	strlen
#endif
	.size	off1, .-off1

	.p2align 2
	.global	off2
	.thumb_func
	.type	off2, %function
off2:
	and	r1, r1, #7
	movs	r3, #102
	adds	r1, r1, #48
	strb	r3, [r0]
	strb	r1, [r0, #1]
#if OFF
	push	{r4, lr}
	adds	r0, r0, #AT(2)
	bl	strlen
	adds	r0, r0, #ADD(2)
	pop	{r4, pc}
#else
	b	strlen
#endif
	.size	off2, .-off2

	.p2align 2
	.global	offm
	.thumb_func
	.type	offm, %function
offm:
	movs	r3, #102
	strb	r3, [r0]
	strb	r1, [r0, #1]
#if OFF
	push	{r4, lr}
	adds	r0, r0, #AT(2)
	bl	strlen
	adds	r0, r0, #ADD(2)
	pop	{r4, pc}
#else
	b	strlen
#endif
	.size	offm, .-offm

	.p2align 2
	.global	bound
	.thumb_func
	.type	bound, %function
bound:
	and	r1, r1, #7
	movs	r3, #102
	adds	r1, r1, #48
	strb	r3, [r0]
	strb	r1, [r0, #1]
	b	strlen
	.size	bound, .-bound
