@ The code of `lit.c` as arm-none-eabi-gcc 16.2.1 makes it with -mthumb -mcpu=cortex-m4
@ -Os: every `strcat` of the source is a call of `strcat`, with the literal for a second
@ argument (issue #238; `lit.S` has the code of -O2, which calls `strlen` and stores the
@ characters).
@
@ BAD makes it the code of another program:
@   1  `t_two` and `t_len` pass one byte beyond the destination;
@   2  the literal passed has another character (`"xz"` for `"xy"`);
@   3  the literals are in memory that can be written, where nothing says they still hold
@      their characters when the call is made;
@   4  `t_after` returns one more than the length it took;
@   5  the constant array `t_arr` passes holds another character.
@ CPY=1 makes `t_digit` call `strcpy` with the end of the string it stored, which GCC does
@ not do for a literal: the character, no terminator, and `strcpy(p + 1, "xy")` (with
@ BAD=1, to one byte beyond the end).
#ifndef BAD
#define BAD 0
#endif
#ifndef CPY
#define CPY 0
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
#if BAD == 3
	.data
#else
	.section	.rodata.str1.1,"aMS",%progbits,1
#endif
.LC0:
	.ascii	"x\000"
	.text
	.global	t_one
	.thumb_func
	.type	t_one, %function
t_one:
	ldr	r1, .L2
	b	strcat
.L3:
	.align	2
.L2:
	.word	.LC0
	.size	t_one, .-t_one
#if BAD == 3
	.data
#else
	.section	.rodata.str1.1
#endif
.LC1:
#if BAD == 2
	.ascii	"xz\000"
#else
	.ascii	"xy\000"
#endif
	.text
	.global	t_two
	.thumb_func
	.type	t_two, %function
t_two:
	ldr	r1, .L5
#if BAD == 1
	adds	r0, r0, #1
#endif
	b	strcat
.L6:
	.align	2
.L5:
	.word	.LC1
	.size	t_two, .-t_two
	.global	t_ret
	.thumb_func
	.type	t_ret, %function
t_ret:
	ldr	r1, .L8
	b	strcat
.L9:
	.align	2
.L8:
	.word	.LC1
	.size	t_ret, .-t_ret
#if BAD == 3
	.data
#else
	.section	.rodata.str1.1
#endif
.LC2:
	.ascii	"a string literal of some length, more than the comp"
	.ascii	"iler stores inline\000"
	.text
	.global	t_long
	.thumb_func
	.type	t_long, %function
t_long:
	ldr	r1, .L11
	b	strcat
.L12:
	.align	2
.L11:
	.word	.LC2
	.size	t_long, .-t_long
	.global	t_len
	.thumb_func
	.type	t_len, %function
t_len:
	push	{r3, lr}
	ldr	r1, .L14
#if BAD == 1
	adds	r0, r0, #1
#endif
	bl	strcat
	pop	{r3, lr}
	b	strlen
.L15:
	.align	2
.L14:
	.word	.LC1
	.size	t_len, .-t_len
#if BAD == 3
	.data
#else
	.section	.rodata.str1.1
#endif
.LC3:
	.ascii	"y\000"
	.text
	.global	t_twice
	.thumb_func
	.type	t_twice, %function
t_twice:
	push	{r3, lr}
	ldr	r1, .L17
	bl	strcat
	pop	{r3, lr}
	ldr	r1, .L17+4
	b	strcat
.L18:
	.align	2
.L17:
	.word	.LC0
	.word	.LC3
	.size	t_twice, .-t_twice
	.global	t_after
	.thumb_func
	.type	t_after, %function
t_after:
	push	{r3, r4, r5, lr}
	mov	r5, r0
	bl	strlen
	ldr	r1, .L20
	mov	r4, r0
	mov	r0, r5
	bl	strcat
	mov	r0, r4
#if BAD == 4
	adds	r0, r0, #1
#endif
	pop	{r3, r4, r5, pc}
.L21:
	.align	2
.L20:
	.word	.LC1
	.size	t_after, .-t_after
	.global	t_both
	.thumb_func
	.type	t_both, %function
t_both:
	push	{r3, r4, r5, lr}
	mov	r4, r0
	bl	strlen
	ldr	r1, .L23
	mov	r5, r0
	mov	r0, r4
	bl	strcat
	mov	r0, r4
	bl	strlen
	add	r0, r0, r5
	pop	{r3, r4, r5, pc}
.L24:
	.align	2
.L23:
	.word	.LC1
	.size	t_both, .-t_both
	.global	t_local
	.thumb_func
	.type	t_local, %function
t_local:
	push	{lr}
	sub	sp, sp, #36
	mov	r1, r0
	mov	r0, sp
	bl	strcpy
	ldr	r1, .L26
	mov	r0, sp
	bl	strcat
	mov	r0, sp
	bl	use
	add	sp, sp, #36
	pop	{pc}
.L27:
	.align	2
.L26:
	.word	.LC1
	.size	t_local, .-t_local
	.global	t_loclen
	.thumb_func
	.type	t_loclen, %function
t_loclen:
	push	{lr}
	sub	sp, sp, #36
	mov	r1, r0
	mov	r0, sp
	bl	strcpy
	ldr	r1, .L29
	mov	r0, sp
	bl	strcat
	mov	r0, sp
	bl	strlen
	add	sp, sp, #36
	pop	{pc}
.L30:
	.align	2
.L29:
	.word	.LC1
	.size	t_loclen, .-t_loclen
	.global	t_digit
	.thumb_func
	.type	t_digit, %function
t_digit:
	movs	r3, #10
	udiv	r2, r1, r3
	mls	r1, r2, r3, r1
	adds	r1, r1, #48
#if CPY
#if BAD == 1
	strb	r1, [r0], #2
#else
	strb	r1, [r0], #1
#endif
	ldr	r1, .L32
	b	strcpy
#else
	movs	r3, #0
	strb	r1, [r0]
	strb	r3, [r0, #1]
	ldr	r1, .L32
	b	strcat
#endif
.L33:
	.align	2
.L32:
	.word	.LC1
	.size	t_digit, .-t_digit
	.global	t_store
	.thumb_func
	.type	t_store, %function
t_store:
	movs	r3, #0
	strb	r3, [r1]
	ldr	r1, .L35
	b	strcat
.L36:
	.align	2
.L35:
	.word	.LC1
	.size	t_store, .-t_store
	.global	t_call
	.thumb_func
	.type	t_call, %function
t_call:
	push	{r4, lr}
	mov	r4, r0
	bl	use
	mov	r0, r4
	ldr	r1, .L38
	pop	{r4, lr}
	b	strcat
.L39:
	.align	2
.L38:
	.word	.LC1
	.size	t_call, .-t_call
	.global	t_glob
	.thumb_func
	.type	t_glob, %function
t_glob:
	ldr	r1, .L41
	ldr	r0, .L41+4
	b	strcat
.L42:
	.align	2
.L41:
	.word	.LC1
	.word	g
	.size	t_glob, .-t_glob
#if BAD == 3
	.data
#else
	.section	.rodata.str1.1
#endif
.LC4:
	.ascii	"yz\000"
	.text
	.global	t_cond
	.thumb_func
	.type	t_cond, %function
t_cond:
	cbz	r1, .L44
	ldr	r1, .L46
.L45:
	b	strcat
.L44:
	ldr	r1, .L46+4
	b	.L45
.L47:
	.align	2
.L46:
	.word	.LC0
	.word	.LC4
	.size	t_cond, .-t_cond
	.global	t_arr
	.thumb_func
	.type	t_arr, %function
t_arr:
	ldr	r1, .L49
	b	strcat
.L50:
	.align	2
.L49:
	.word	.LANCHOR0
	.size	t_arr, .-t_arr
	.global	t_other
	.thumb_func
	.type	t_other, %function
t_other:
	push	{r4, lr}
	mov	r4, r1
	ldr	r1, .L52
	bl	strcat
	mov	r0, r4
	pop	{r4, lr}
	b	strlen
.L53:
	.align	2
.L52:
	.word	.LC1
	.size	t_other, .-t_other
	.global	t_cut
	.thumb_func
	.type	t_cut, %function
t_cut:
	push	{lr}
	sub	sp, sp, #36
	mov	r1, r0
	mov	r0, sp
	bl	strcpy
	ldr	r1, .L55
	mov	r0, sp
	bl	strcat
	movs	r3, #0
	mov	r0, sp
	strb	r3, [sp, #1]
	bl	strlen
	add	sp, sp, #36
	pop	{pc}
.L56:
	.align	2
.L55:
	.word	.LC1
	.size	t_cut, .-t_cut
	.global	t_cuts
	.thumb_func
	.type	t_cuts, %function
t_cuts:
	push	{r3, lr}
	ldr	r1, .L58
	bl	strcat
	movs	r2, #0
	strb	r2, [r0, #1]
	pop	{r3, lr}
	b	strlen
.L59:
	.align	2
.L58:
	.word	.LC1
	.size	t_cuts, .-t_cuts
	.global	t_empty
	.thumb_func
	.type	t_empty, %function
t_empty:
	bx	lr
	.size	t_empty, .-t_empty
	.global	t_var
	.thumb_func
	.type	t_var, %function
t_var:
	b	strcat
	.size	t_var, .-t_var
	.section	.rodata
	.set	.LANCHOR0,. + 0
	.type	suffix, %object
	.size	suffix, 3
suffix:
#if BAD == 5
	.ascii	"xz\000"
#else
	.ascii	"xy\000"
#endif
