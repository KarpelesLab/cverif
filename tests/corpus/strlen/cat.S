@ The code of `cat.c`: what arm-none-eabi-gcc 16.2.1 makes of it with -mthumb
@ -mcpu=cortex-m4 -O2, kept here so that the tests do not depend on the installed compiler
@ making these calls (issue #238).  Where the function stored the string `strcat` appends
@ to, the code calls `strcpy` with the end of that string for a destination, and leaves out
@ the store of the terminator the call overwrites (`c_plain`, `c_empty`, `c_local`,
@ `c_glob`, `c_twice`, `c_len`, and `c_long`, which copies its literal without it;
@ `c_stores`, `c_digit` and `c_beyond` store it).  The others call `strcat`;
@ `c_kept` is `c_long` as -Os makes it, the literal copied by a call of `strcpy`.
@
@ BAD makes it the code of another program:
@   1  the destination is one byte beyond the end of the string;
@   2  a byte the source stored is another, or is not stored (`c_beyond`: the one after the
@      terminator; `c_long`: the last character);
@   3  another string is copied (`c_local`: what the second argument register held;
@      `c_twice`: the two strings exchanged);
@   4  `strcpy` one, two or three bytes beyond the destination where the source does not
@      know the string there: nothing stored (`c_unknown`), a byte that may be null stored
@      (`c_maybe`), the string stored elsewhere (`c_other`), a store through another
@      pointer (`c_alias`) or a call (`c_call`) since, the string stored on one way only
@      (`c_way`);
@   5  `c_ret` calls `strcpy` and returns what it returns, the end of the string.
@ FOLD=1 makes `c_ret` call `strcpy` and return its first argument, which GCC does not do
@ and is what the source returns.
#ifndef BAD
#define BAD 0
#endif
#ifndef FOLD
#define FOLD 0
#endif
#if BAD == 1
#define END(n) ((n) + 1)
#else
#define END(n) (n)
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
	.section	.rodata.str1.4,"aMS",%progbits,1
	.align	2
.LC0:
#if BAD == 2
	.ascii	"ac\000"
#else
	.ascii	"ab\000"
#endif
.LC1:
	.ascii	"a string literal of some length, more than the compiler stores inline\000"
	.text

	.p2align 2
	.global	c_plain
	.thumb_func
	.type	c_plain, %function
c_plain:
	ldr	r3, .L3
	ldrh	r3, [r3]
	strh	r3, [r0], #END(2)
	b	strcpy
	.align	2
.L3:
	.word	.LC0
	.size	c_plain, .-c_plain

	.p2align 2
	.global	c_stores
	.thumb_func
	.type	c_stores, %function
c_stores:
	ldr	r3, .L6
	str	r3, [r0], #END(3)
	b	strcpy
	.align	2
.L6:
#if BAD == 2
	.word	6513505
#else
	.word	6513249
#endif
	.size	c_stores, .-c_stores

	.p2align 2
	.global	c_digit
	.thumb_func
	.type	c_digit, %function
c_digit:
	ldr	r3, .L9
	umull	ip, r3, r3, r2
	lsrs	r3, r3, #3
	add	r3, r3, r3, lsl #2
	sub	r2, r2, r3, lsl #1
	movs	r3, #102
	strb	r3, [r0]
#if BAD == 2
	adds	r2, r2, #49
#else
	adds	r2, r2, #48
#endif
	movs	r3, #0
	strb	r2, [r0, #1]
#if BAD == 1
	strb	r3, [r0, #2]
	adds	r0, r0, #3
#else
	strb	r3, [r0, #2]!
#endif
	b	strcpy
	.align	2
.L9:
	.word	-858993459
	.size	c_digit, .-c_digit

	.p2align 2
	.global	c_empty
	.thumb_func
	.type	c_empty, %function
c_empty:
#if BAD == 1
	adds	r0, r0, #1
#endif
	b	strcpy
	.size	c_empty, .-c_empty

	.p2align 2
	.global	c_beyond
	.thumb_func
	.type	c_beyond, %function
c_beyond:
	mov	r2, #97
	movs	r3, #122
	strh	r2, [r0]
#if BAD != 2
	strb	r3, [r0, #2]
#endif
	adds	r0, r0, #END(1)
	b	strcpy
	.size	c_beyond, .-c_beyond

	.p2align 2
	.global	c_local
	.thumb_func
	.type	c_local, %function
c_local:
	push	{lr}
	sub	sp, sp, #36
#if BAD != 3
	mov	r1, r0
#endif
#if BAD == 2
	movw	r3, #25441
#else
	movw	r3, #25185
#endif
	add	r0, sp, #END(2)
	strh	r3, [sp]
	bl	strcpy
	mov	r0, sp
	bl	use
	add	sp, sp, #36
	pop	{pc}
	.size	c_local, .-c_local

	.p2align 2
	.global	c_glob
	.thumb_func
	.type	c_glob, %function
c_glob:
	ldr	r2, .L12
	ldr	r3, .L12+4
	ldrh	r2, [r2]
	strh	r2, [r3], #END(2)
	mov	r1, r0
	mov	r0, r3
	b	strcpy
	.align	2
.L12:
	.word	.LC0
	.word	g
	.size	c_glob, .-c_glob

	.p2align 2
	.global	c_twice
	.thumb_func
	.type	c_twice, %function
c_twice:
	push	{r4, lr}
	ldr	r3, .L16
	sub	sp, sp, #8
	ldrh	r3, [r3]
#if BAD == 3
	str	r1, [sp, #4]
	mov	r1, r2
#else
	str	r2, [sp, #4]
#endif
	mov	r4, r0
	strh	r3, [r0], #END(2)
	bl	strcpy
	ldr	r1, [sp, #4]
	mov	r0, r4
	add	sp, sp, #8
	pop	{r4, lr}
	b	strcat
	.align	2
.L16:
	.word	.LC0
	.size	c_twice, .-c_twice

	.p2align 2
	.global	c_len
	.thumb_func
	.type	c_len, %function
c_len:
	push	{r4, lr}
	ldr	r3, .L20
	ldrh	r3, [r3]
	mov	r4, r0
	strh	r3, [r0], #END(2)
	bl	strcpy
	mov	r0, r4
	pop	{r4, lr}
	b	strlen
	.align	2
.L20:
	.word	.LC0
	.size	c_len, .-c_len

	.p2align 2
	.global	c_long
	.thumb_func
	.type	c_long, %function
c_long:
	push	{r4, lr}
#if BAD == 2
	movs	r2, #68
#else
	movs	r2, #69
#endif
	mov	r4, r1
	ldr	r1, .L4
	bl	memcpy
	mov	r1, r4
	adds	r0, r0, #END(69)
	pop	{r4, lr}
	b	strcpy
	.align	2
.L4:
	.word	.LC1
	.size	c_long, .-c_long

	.p2align 2
	.global	c_kept
	.thumb_func
	.type	c_kept, %function
c_kept:
	push	{r4, lr}
	mov	r4, r1
	ldr	r1, .L2
	bl	strcpy
	mov	r1, r4
	pop	{r4, lr}
	b	strcat
	.align	2
.L2:
	.word	.LC1
	.size	c_kept, .-c_kept

	.p2align 2
	.global	c_ret
	.thumb_func
	.type	c_ret, %function
c_ret:
#if BAD == 5
	ldr	r3, .L23
	ldrh	r3, [r3]
	strh	r3, [r0], #2
	b	strcpy
#elif FOLD == 1
	push	{r4, lr}
	ldr	r3, .L23
	ldrh	r3, [r3]
	mov	r4, r0
	strh	r3, [r0], #2
	bl	strcpy
	mov	r0, r4
	pop	{r4, pc}
#else
	ldr	r3, .L23
	ldrh	r2, [r3]
	ldrb	r3, [r3, #2]
	strh	r2, [r0]
	strb	r3, [r0, #2]
	b	strcat
#endif
	.align	2
.L23:
	.word	.LC0
	.size	c_ret, .-c_ret

	.p2align 2
	.global	c_unknown
	.thumb_func
	.type	c_unknown, %function
c_unknown:
#if BAD == 4
	adds	r0, r0, #2
	b	strcpy
#else
	b	strcat
#endif
	.size	c_unknown, .-c_unknown

	.p2align 2
	.global	c_maybe
	.thumb_func
	.type	c_maybe, %function
c_maybe:
	mov	ip, #97
	movs	r3, #0
	bfi	r3, ip, #0, #8
	mov	ip, #98
	bfi	r3, ip, #8, #8
	bfi	r3, r2, #16, #8
#if BAD == 4
	str	r3, [r0], #3
	b	strcpy
#else
	str	r3, [r0]
	b	strcat
#endif
	.size	c_maybe, .-c_maybe

	.p2align 2
	.global	c_alias
	.thumb_func
	.type	c_alias, %function
c_alias:
	ldr	r3, .L33
	mov	ip, r1
	mov	r1, r2
	ldrh	r2, [r3]
	ldrb	r3, [r3, #2]
	strb	r3, [r0, #2]
	movs	r3, #0
	strh	r2, [r0]
	strb	r3, [ip]
#if BAD == 4
	adds	r0, r0, #2
	b	strcpy
#else
	b	strcat
#endif
	.align	2
.L33:
	.word	.LC0
	.size	c_alias, .-c_alias

	.p2align 2
	.global	c_call
	.thumb_func
	.type	c_call, %function
c_call:
	push	{lr}
	ldr	r3, .L37
	ldrh	r2, [r3]
	ldrb	r3, [r3, #2]
	sub	sp, sp, #12
	strh	r2, [r0]
	strb	r3, [r0, #2]
	strd	r1, r0, [sp]
	bl	other
	ldrd	r1, r0, [sp]
	add	sp, sp, #12
	ldr	lr, [sp], #4
#if BAD == 4
	adds	r0, r0, #2
	b	strcpy
#else
	b	strcat
#endif
	.align	2
.L37:
	.word	.LC0
	.size	c_call, .-c_call

	.p2align 2
	.global	c_way
	.thumb_func
	.type	c_way, %function
c_way:
	push	{lr}
	sub	sp, sp, #12
	cbz	r1, .L40
	movs	r3, #97
	strh	r3, [sp]
.L40:
	mov	r1, r0
#if BAD == 4
	add	r0, sp, #1
	bl	strcpy
#else
	mov	r0, sp
	bl	strcat
#endif
	mov	r0, sp
	bl	use
	add	sp, sp, #12
	pop	{pc}
	.size	c_way, .-c_way

	.p2align 2
	.global	c_other
	.thumb_func
	.type	c_other, %function
c_other:
	ldr	ip, .L28
	mov	r3, r0
	mov	r0, r1
	ldrh	r1, [ip]
	strh	r1, [r3]
	ldrb	r1, [ip, #2]
	strb	r1, [r3, #2]
	mov	r1, r2
#if BAD == 4
	adds	r0, r0, #2
	b	strcpy
#else
	b	strcat
#endif
	.align	2
.L28:
	.word	.LC0
	.size	c_other, .-c_other
