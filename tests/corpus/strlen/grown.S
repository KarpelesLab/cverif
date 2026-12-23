@ The code of `grown.c`: what arm-none-eabi-gcc 16.2.1 makes of it with -mthumb
@ -mcpu=cortex-m4 -O2, kept here so that the tests do not depend on the installed compiler
@ folding these calls (issue #238).  `a_one`, `a_ptr`, `a_cut`, `a_cond`, `a_twice`, `a_cpy`,
@ `a_str`, `a_beside` and `a_within` call `strlen` once and return its value plus what they
@ appended; the others call it again.
@
@ BAD makes it the code of another program:
@   1  the length returned without a second call is one too many (`a_cond`: where nothing
@      was appended);
@   2  the second call is left out, and the first length plus one returned, where that is
@      not the length: the character appended may be null (`a_var`), no terminator is
@      stored (`a_open`), another pointer is stored through (`a_alias`, `a_after`, `a_vol`),
@      a function is called (`a_call`), a byte below the end is stored (`a_below`), the
@      first length is that of another string (`a_other`), two characters are appended
@      (`a_two`); and in `a_reach`, where a local the string may be in is stored to, the
@      second length is taken to be no less than the first.
@ FOLD=1 leaves out the second call of `a_two` and returns the first length plus two, which
@ GCC does not do and is the source's length all the same.
#ifndef BAD
#define BAD 0
#endif
#ifndef FOLD
#define FOLD 0
#endif
#if BAD == 1
#define MORE(n) ((n) + 1)
#else
#define MORE(n) (n)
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
	.global	a_one
	.thumb_func
	.type	a_one, %function
a_one:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	mov	r3, #120
	strh	r3, [r4, r0]
	adds	r0, r0, #MORE(1)
	pop	{r4, pc}
	.size	a_one, .-a_one

	.p2align 2
	.global	a_ptr
	.thumb_func
	.type	a_ptr, %function
a_ptr:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	mov	r3, #120
	strh	r3, [r4, r0]
	adds	r0, r0, #MORE(1)
	pop	{r4, pc}
	.size	a_ptr, .-a_ptr

	.p2align 2
	.global	a_cut
	.thumb_func
	.type	a_cut, %function
a_cut:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	movs	r3, #0
	strb	r3, [r4, r0]
#if BAD == 1
	adds	r0, r0, #1
#endif
	pop	{r4, pc}
	.size	a_cut, .-a_cut

	.p2align 2
	.global	a_cond
	.thumb_func
	.type	a_cond, %function
a_cond:
	push	{r4, lr}
	sub	sp, sp, #8
	mov	r4, r0
	str	r1, [sp, #4]
	bl	strlen
	ldr	r1, [sp, #4]
	cbz	r1, .L8
	mov	r3, #120
	strh	r3, [r4, r0]
#if BAD != 1
	adds	r0, r0, #1
#endif
.L8:
#if BAD == 1
	adds	r0, r0, #1
#endif
	add	sp, sp, #8
	pop	{r4, pc}
	.size	a_cond, .-a_cond

	.p2align 2
	.global	a_twice
	.thumb_func
	.type	a_twice, %function
a_twice:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	mov	r1, #120
	adds	r3, r4, r0
	strh	r1, [r4, r0]
	mov	r2, #121
	strh	r2, [r3, #1]
	adds	r0, r0, #MORE(2)
	pop	{r4, pc}
	.size	a_twice, .-a_twice

	.p2align 2
	.global	a_cpy
	.thumb_func
	.type	a_cpy, %function
a_cpy:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	ldr	r3, .L10
	adds	r2, r4, r0
	ldrh	r1, [r3]
	strh	r1, [r4, r0]
	ldrb	r3, [r3, #2]
	strb	r3, [r2, #2]
	adds	r0, r0, #MORE(2)
	pop	{r4, pc}
	.align	2
.L10:
	.word	.LC0
	.size	a_cpy, .-a_cpy

	.p2align 2
	.global	a_str
	.thumb_func
	.type	a_str, %function
a_str:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	ldr	r3, .L14
	adds	r2, r4, r0
	ldrh	r1, [r3]
	strh	r1, [r4, r0]
	ldrb	r3, [r3, #2]
	strb	r3, [r2, #2]
	adds	r0, r0, #MORE(2)
	pop	{r4, pc}
	.align	2
.L14:
	.word	.LC0
	.size	a_str, .-a_str

	.p2align 2
	.global	a_beside
	.thumb_func
	.type	a_beside, %function
a_beside:
	push	{r4, lr}
	sub	sp, sp, #8
	mov	r4, r0
	add	r0, sp, #4
	bl	init
	mov	r0, r4
	bl	strlen
	ldr	r3, [sp, #4]
	mov	r1, #120
	adds	r2, r0, #MORE(1)
	strh	r1, [r4, r0]
	adds	r0, r2, r3
	add	sp, sp, #8
	pop	{r4, pc}
	.size	a_beside, .-a_beside

	.p2align 2
	.global	a_within
	.thumb_func
	.type	a_within, %function
a_within:
	push	{r4, lr}
	sub	sp, sp, #8
	movs	r3, #97
	mov	r0, sp
	strh	r3, [sp]
	bl	get
	mov	r4, r0
	bl	strlen
	mov	r3, #120
	strh	r3, [r4, r0]
	adds	r0, r0, #MORE(1)
	add	sp, sp, #8
	pop	{r4, pc}
	.size	a_within, .-a_within

	.p2align 2
	.global	a_local
	.thumb_func
	.type	a_local, %function
a_local:
	push	{lr}
	sub	sp, sp, #20
	ldrh	r2, [r0]
	strh	r2, [sp]
	movs	r3, #0
	mov	r0, sp
	strb	r3, [sp, #2]
	bl	strlen
	mov	r3, #47
	strh	r3, [sp, r0]
	mov	r0, sp
	bl	strlen
	mov	r1, r0
	mov	r0, sp
	bl	use2
	add	sp, sp, #20
	pop	{pc}
	.size	a_local, .-a_local

	.p2align 2
	.global	a_two
	.thumb_func
	.type	a_two, %function
a_two:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	movw	r1, 31096
	adds	r3, r4, r0
	strh	r1, [r4, r0]
	movs	r2, #0
	strb	r2, [r3, #2]
#if BAD == 2
	adds	r0, r0, #1
	pop	{r4, pc}
#elif FOLD == 1
	adds	r0, r0, #2
	pop	{r4, pc}
#else
	mov	r0, r4
	pop	{r4, lr}
	b	strlen
#endif
	.size	a_two, .-a_two

	.p2align 2
	.global	a_var
	.thumb_func
	.type	a_var, %function
a_var:
	push	{r4, lr}
	sub	sp, sp, #8
	mov	r4, r0
	str	r1, [sp, #4]
	bl	strlen
	ldr	r1, [sp, #4]
	strb	r1, [r4, r0]
	adds	r3, r4, r0
	movs	r2, #0
#if BAD == 2
	strb	r2, [r3, #1]
	adds	r0, r0, #1
	add	sp, sp, #8
	pop	{r4, pc}
#else
	mov	r0, r4
	strb	r2, [r3, #1]
	add	sp, sp, #8
	pop	{r4, lr}
	b	strlen
#endif
	.size	a_var, .-a_var

	.p2align 2
	.global	a_open
	.thumb_func
	.type	a_open, %function
a_open:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	movs	r3, #120
	strb	r3, [r4, r0]
#if BAD == 2
	adds	r0, r0, #1
	pop	{r4, pc}
#else
	mov	r0, r4
	pop	{r4, lr}
	b	strlen
#endif
	.size	a_open, .-a_open

	.p2align 2
	.global	a_alias
	.thumb_func
	.type	a_alias, %function
a_alias:
	push	{r4, lr}
	sub	sp, sp, #8
	mov	r4, r0
	str	r1, [sp, #4]
	bl	strlen
	ldr	r1, [sp, #4]
	mov	r3, r0
	movs	r0, #0
	strb	r0, [r1]
	mov	r2, #120
#if BAD == 2
	strh	r2, [r4, r3]
	adds	r0, r3, #1
	add	sp, sp, #8
	pop	{r4, pc}
#else
	mov	r0, r4
	strh	r2, [r4, r3]
	add	sp, sp, #8
	pop	{r4, lr}
	b	strlen
#endif
	.size	a_alias, .-a_alias

	.p2align 2
	.global	a_after
	.thumb_func
	.type	a_after, %function
a_after:
	push	{r4, lr}
	sub	sp, sp, #8
	mov	r4, r0
	str	r1, [sp, #4]
	bl	strlen
	ldr	r1, [sp, #4]
	mov	r2, #120
	strh	r2, [r4, r0]
	movs	r3, #0
#if BAD == 2
	strb	r3, [r1]
	adds	r0, r0, #1
	add	sp, sp, #8
	pop	{r4, pc}
#else
	mov	r0, r4
	strb	r3, [r1]
	add	sp, sp, #8
	pop	{r4, lr}
	b	strlen
#endif
	.size	a_after, .-a_after

	.p2align 2
	.global	a_call
	.thumb_func
	.type	a_call, %function
a_call:
#if BAD == 2
	push	{r4, r5, r6, lr}
	mov	r4, r0
	bl	strlen
	mov	r5, r0
	mov	r3, #120
	strh	r3, [r4, r0]
	bl	other
	adds	r0, r5, #1
	pop	{r4, r5, r6, pc}
#else
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	mov	r3, #120
	strh	r3, [r4, r0]
	bl	other
	mov	r0, r4
	pop	{r4, lr}
	b	strlen
#endif
	.size	a_call, .-a_call

	.p2align 2
	.global	a_below
	.thumb_func
	.type	a_below, %function
a_below:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	mov	r2, #120
	strh	r2, [r4, r0]
	movs	r3, #0
	strb	r3, [r4, #1]
#if BAD == 2
	adds	r0, r0, #1
	pop	{r4, pc}
#else
	mov	r0, r4
	pop	{r4, lr}
	b	strlen
#endif
	.size	a_below, .-a_below

	.p2align 2
	.global	a_reach
	.thumb_func
	.type	a_reach, %function
a_reach:
	push	{r4, r5, lr}
	sub	sp, sp, #12
	movs	r3, #97
	mov	r0, sp
	strh	r3, [sp]
	bl	get
	mov	r5, r0
	bl	strlen
	mov	r3, #120
	strh	r3, [r5, r0]
	mov	r4, r0
	movs	r3, #0
#if BAD == 2
	strb	r3, [sp]
	movs	r0, #1
#else
	mov	r0, r5
	strb	r3, [sp]
	bl	strlen
	cmp	r0, r4
	ite	cc
	movcc	r0, #0
	movcs	r0, #1
#endif
	add	sp, sp, #12
	pop	{r4, r5, pc}
	.size	a_reach, .-a_reach

	.p2align 2
	.global	a_vol
	.thumb_func
	.type	a_vol, %function
a_vol:
	push	{r4, lr}
	sub	sp, sp, #8
	mov	r4, r0
	str	r1, [sp, #4]
	bl	strlen
	ldr	r1, [sp, #4]
	mov	r2, #120
	strh	r2, [r4, r0]
	movs	r3, #0
#if BAD == 2
	strb	r3, [r1]
	adds	r0, r0, #1
	add	sp, sp, #8
	pop	{r4, pc}
#else
	mov	r0, r4
	strb	r3, [r1]
	add	sp, sp, #8
	pop	{r4, lr}
	b	strlen
#endif
	.size	a_vol, .-a_vol

	.p2align 2
	.global	a_other
	.thumb_func
	.type	a_other, %function
a_other:
	push	{r4, lr}
	mov	r4, r0
	mov	r0, r1
	bl	strlen
	mov	r3, #120
	strh	r3, [r4, r0]
#if BAD == 2
	adds	r0, r0, #1
	pop	{r4, pc}
#else
	mov	r0, r4
	pop	{r4, lr}
	b	strlen
#endif
	.size	a_other, .-a_other

	.section	.rodata.str1.4,"aMS",%progbits,1
	.align	2
.LC0:
	.ascii	"xy\000"
