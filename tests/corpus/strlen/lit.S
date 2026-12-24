@ The code of `lit.c`: what arm-none-eabi-gcc 16.2.1 makes of it with -mthumb
@ -mcpu=cortex-m4 -O2, kept here so that the tests do not depend on the installed compiler
@ making these calls (issue #238).  `strcat(d, "xy")` is a call of `strlen(d)` and the
@ stores of the characters and the terminator at `d` plus what it returned (`t_long`: a
@ call of `memcpy` to there).  The length of the string is known from then on: `t_len`
@ returns the value of its one call plus two, `t_twice` stores its second literal one
@ byte further, `t_after` and `t_both` use the length they took before, `t_cond` takes it
@ once for either literal, and `t_loclen` stores nothing at all into its local, whose
@ length is all it returns.  `t_digit` knows where its string ends and makes no call.
@ `t_arr` reads its constant array where the others read a literal, `t_cut` and `t_cuts`
@ take the length again after the store that may end the string at once, `t_empty` does
@ nothing, and `t_var` calls `strcat`.
@
@ BAD makes it the code of another program:
@   1  the characters are stored one byte beyond the end of the string (and the lengths
@      returned are one more);
@   2  the terminator is not stored (`t_long`: not copied);
@   3  another character is stored (the literals of the image are others);
@   4  the length returned is one more (`t_len`, `t_after`, `t_both`, `t_loclen`);
@   5  the length is taken before the store through another pointer (`t_store`) or the
@      call (`t_call`) that the source makes first;
@   6  `t_twice` stores its second literal over the first; `t_cond` stores the literal of
@      the other way;
@   7  `t_var` calls `strlen` and stores nothing, where the source appends a string that
@      is no literal;
@   8  `t_other` returns the length of the string it appended to plus two, where the
@      source returns the length of another string; `t_cut` and `t_cuts` return 77 where
@      the string they appended to had two characters or more, and 1 as the source does
@      only for a shorter one;
@   9  `t_empty` stores a null character at the start of the string.
@ AGAIN=1 makes `t_both` the code of -O1, which takes the length again with a second call
@ of `strlen` after its stores (with BAD=4, one more is returned).
#ifndef BAD
#define BAD 0
#endif
#ifndef AGAIN
#define AGAIN 0
#endif
#if BAD == 1
#define END adds r0, r0, #1
#else
#define END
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
#if BAD == 3
	.ascii	"z\000"
#else
	.ascii	"x\000"
#endif
	.text
	.p2align 2,,3
	.global	t_one
	.thumb_func
	.type	t_one, %function
t_one:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	END
	ldr	r3, .L4
#if BAD == 2
	ldrb	r3, [r3]
	strb	r3, [r4, r0]
#else
	ldrh	r3, [r3]
	strh	r3, [r4, r0]
#endif
	pop	{r4, pc}
.L5:
	.align	2
.L4:
	.word	.LC0
	.size	t_one, .-t_one
	.section	.rodata.str1.4
	.align	2
.LC1:
#if BAD == 3
	.ascii	"xz\000"
#else
	.ascii	"xy\000"
#endif
	.text
	.p2align 2,,3
	.global	t_two
	.thumb_func
	.type	t_two, %function
t_two:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	END
	ldr	r3, .L8
	adds	r2, r4, r0
	ldrh	r1, [r3]
	strh	r1, [r4, r0]
	ldrb	r3, [r3, #2]
#if !(BAD == 2)
	strb	r3, [r2, #2]
#endif
	pop	{r4, pc}
.L9:
	.align	2
.L8:
	.word	.LC1
	.size	t_two, .-t_two
	.p2align 2,,3
	.global	t_ret
	.thumb_func
	.type	t_ret, %function
t_ret:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	END
	ldr	r3, .L12
	adds	r2, r4, r0
	ldrh	r1, [r3]
	strh	r1, [r4, r0]
	ldrb	r3, [r3, #2]
#if !(BAD == 2)
	strb	r3, [r2, #2]
#endif
	mov	r0, r4
	pop	{r4, pc}
.L13:
	.align	2
.L12:
	.word	.LC1
	.size	t_ret, .-t_ret
	.section	.rodata.str1.4
	.align	2
.LC2:
	.ascii	"a string literal of some length, more than the comp"
#if BAD == 3
	.ascii	"iler stores inlinE\000"
#else
	.ascii	"iler stores inline\000"
#endif
	.text
	.p2align 2,,3
	.global	t_long
	.thumb_func
	.type	t_long, %function
t_long:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	END
	ldr	r1, .L16
	adds	r0, r4, r0
#if BAD == 2
	movs	r2, #69
#else
	movs	r2, #70
#endif
	pop	{r4, lr}
	b	memcpy
.L17:
	.align	2
.L16:
	.word	.LC2
	.size	t_long, .-t_long
	.p2align 2,,3
	.global	t_len
	.thumb_func
	.type	t_len, %function
t_len:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	END
	ldr	r3, .L20
	adds	r2, r4, r0
	ldrh	r1, [r3]
	strh	r1, [r4, r0]
	ldrb	r3, [r3, #2]
#if !(BAD == 2)
	strb	r3, [r2, #2]
#endif
#if BAD == 4
	adds	r0, r0, #3
#else
	adds	r0, r0, #2
#endif
	pop	{r4, pc}
.L21:
	.align	2
.L20:
	.word	.LC1
	.size	t_len, .-t_len
	.section	.rodata.str1.4
	.align	2
.LC3:
#if BAD == 3
	.ascii	"w\000"
#else
	.ascii	"y\000"
#endif
	.text
	.p2align 2,,3
	.global	t_twice
	.thumb_func
	.type	t_twice, %function
t_twice:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	END
	ldr	r2, .L24
	adds	r3, r0, #1
	ldrh	r2, [r2]
#if BAD == 3
	movs	r1, #122
#else
	movs	r1, #120
#endif
	strb	r1, [r4, r0]
#if BAD == 2
	strb	r2, [r4, r3]
#elif BAD == 6
	strh	r2, [r4, r0]
#else
	strh	r2, [r4, r3]
#endif
	pop	{r4, pc}
.L25:
	.align	2
.L24:
	.word	.LC3
	.size	t_twice, .-t_twice
	.p2align 2,,3
	.global	t_after
	.thumb_func
	.type	t_after, %function
t_after:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	END
	ldr	r3, .L28
	adds	r2, r4, r0
	ldrh	r1, [r3]
	strh	r1, [r4, r0]
	ldrb	r3, [r3, #2]
#if !(BAD == 2)
	strb	r3, [r2, #2]
#endif
#if BAD == 4
	adds	r0, r0, #1
#endif
	pop	{r4, pc}
.L29:
	.align	2
.L28:
	.word	.LC1
	.size	t_after, .-t_after
	.p2align 2,,3
	.global	t_both
	.thumb_func
	.type	t_both, %function
#if AGAIN
t_both:
	push	{r3, r4, r5, lr}
	mov	r5, r0
	bl	strlen
	mov	r4, r0
	adds	r2, r5, r0
	ldr	r3, .LA31
	ldrh	r1, [r3]
	ldrb	r3, [r3, #2]
	strh	r1, [r5, r0]
	strb	r3, [r2, #2]
	mov	r0, r5
	bl	strlen
	add	r0, r0, r4
#if BAD == 4
	adds	r0, r0, #1
#endif
	pop	{r3, r4, r5, pc}
.LA32:
	.align	2
.LA31:
	.word	.LC1
#else
t_both:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	END
	ldr	r3, .L32
	adds	r2, r4, r0
	ldrh	r1, [r3]
	strh	r1, [r4, r0]
	ldrb	r1, [r3, #2]
#if !(BAD == 2)
	strb	r1, [r2, #2]
#endif
#if BAD == 4
	adds	r3, r0, #3
#else
	adds	r3, r0, #2
#endif
	add	r0, r0, r3
	pop	{r4, pc}
.L33:
	.align	2
.L32:
	.word	.LC1
#endif
	.size	t_both, .-t_both
	.p2align 2,,3
	.global	t_local
	.thumb_func
	.type	t_local, %function
t_local:
	push	{r4, lr}
	sub	sp, sp, #32
	mov	r1, r0
	mov	r0, sp
	bl	strcpy
	mov	r0, sp
	bl	strlen
	END
	ldr	r3, .L36
	add	r2, sp, r0
	ldrh	r1, [r3]
	ldrb	r3, [r3, #2]
	strh	r1, [sp, r0]
#if !(BAD == 2)
	strb	r3, [r2, #2]
#endif
	mov	r0, sp
	bl	use
	add	sp, sp, #32
	pop	{r4, pc}
.L37:
	.align	2
.L36:
	.word	.LC1
	.size	t_local, .-t_local
	.p2align 2,,3
	.global	t_loclen
	.thumb_func
	.type	t_loclen, %function
t_loclen:
	push	{lr}
	sub	sp, sp, #36
	mov	r1, r0
	mov	r0, sp
	bl	strcpy
	mov	r0, sp
	bl	strlen
	END
#if BAD == 4
	adds	r0, r0, #3
#else
	adds	r0, r0, #2
#endif
	add	sp, sp, #36
	pop	{pc}
	.size	t_loclen, .-t_loclen
	.p2align 2,,3
	.global	t_digit
	.thumb_func
	.type	t_digit, %function
t_digit:
	ldr	r3, .L41
	umull	r2, r3, r3, r1
	lsrs	r3, r3, #3
	add	r3, r3, r3, lsl #2
	mov	r2, r0
	sub	r1, r1, r3, lsl #1
	adds	r1, r1, #48
	ldr	r3, .L41+4
	strb	r1, [r2], #1
	ldrh	r1, [r3]
	ldrb	r3, [r3, #2]
#if BAD == 1
	strh	r1, [r0, #2]
#else
	strh	r1, [r0, #1]
#endif
#if !(BAD == 2)
	strb	r3, [r2, #2]
#endif
	bx	lr
.L42:
	.align	2
.L41:
	.word	-858993459
	.word	.LC1
	.size	t_digit, .-t_digit
	.p2align 2,,3
	.global	t_store
	.thumb_func
	.type	t_store, %function
t_store:
#if BAD == 5
	push	{r4, r5, r6, lr}
	mov	r4, r0
	mov	r5, r1
	bl	strlen
	movs	r3, #0
	strb	r3, [r5]
	ldr	r3, .L45
	adds	r2, r4, r0
	ldrh	r1, [r3]
	strh	r1, [r4, r0]
	ldrb	r3, [r3, #2]
	strb	r3, [r2, #2]
	pop	{r4, r5, r6, pc}
#else
	movs	r3, #0
	push	{r4, lr}
	strb	r3, [r1]
	mov	r4, r0
	bl	strlen
	END
	ldr	r3, .L45
	adds	r2, r4, r0
	ldrh	r1, [r3]
	strh	r1, [r4, r0]
	ldrb	r3, [r3, #2]
#if !(BAD == 2)
	strb	r3, [r2, #2]
#endif
	pop	{r4, pc}
.L46:
#endif
	.align	2
.L45:
	.word	.LC1
	.size	t_store, .-t_store
	.p2align 2,,3
	.global	t_call
	.thumb_func
	.type	t_call, %function
t_call:
#if BAD == 5
	push	{r4, r5, r6, lr}
	mov	r4, r0
	bl	strlen
	mov	r5, r0
	mov	r0, r4
	bl	use
	ldr	r3, .L49
	adds	r2, r4, r5
	ldrh	r1, [r3]
	strh	r1, [r4, r5]
	ldrb	r3, [r3, #2]
	strb	r3, [r2, #2]
	pop	{r4, r5, r6, pc}
#else
	push	{r4, lr}
	mov	r4, r0
	bl	use
	mov	r0, r4
	bl	strlen
	END
	ldr	r3, .L49
	adds	r2, r4, r0
	ldrh	r1, [r3]
	strh	r1, [r4, r0]
	ldrb	r3, [r3, #2]
#if !(BAD == 2)
	strb	r3, [r2, #2]
#endif
	pop	{r4, pc}
.L50:
#endif
	.align	2
.L49:
	.word	.LC1
	.size	t_call, .-t_call
	.p2align 2,,3
	.global	t_glob
	.thumb_func
	.type	t_glob, %function
t_glob:
	push	{r4, lr}
	ldr	r4, .L53
	mov	r0, r4
	bl	strlen
	END
	ldr	r3, .L53+4
	adds	r2, r4, r0
	ldrh	r1, [r3]
	strh	r1, [r4, r0]
	ldrb	r3, [r3, #2]
#if !(BAD == 2)
	strb	r3, [r2, #2]
#endif
	pop	{r4, pc}
.L54:
	.align	2
.L53:
	.word	g
	.word	.LC1
	.size	t_glob, .-t_glob
	.section	.rodata.str1.4
	.align	2
.LC4:
#if BAD == 3
	.ascii	"yw\000"
#else
	.ascii	"yz\000"
#endif
	.text
	.p2align 2,,3
	.global	t_cond
	.thumb_func
	.type	t_cond, %function
t_cond:
	push	{r4, lr}
	sub	sp, sp, #8
	mov	r4, r0
	str	r1, [sp, #4]
	bl	strlen
	END
	ldr	r1, [sp, #4]
	adds	r3, r4, r0
#if BAD == 6
	cbnz	r1, .L56
#else
	cbz	r1, .L56
#endif
	ldr	r3, .L59
#if BAD == 2
	ldrb	r3, [r3]
	strb	r3, [r4, r0]
#else
	ldrh	r3, [r3]
	strh	r3, [r4, r0]
#endif
	add	sp, sp, #8
	pop	{r4, pc}
.L56:
	ldr	r2, .L59+4
	ldrh	r1, [r2]
	ldrb	r2, [r2, #2]
	strh	r1, [r4, r0]
#if !(BAD == 2)
	strb	r2, [r3, #2]
#endif
	add	sp, sp, #8
	pop	{r4, pc}
.L60:
	.align	2
.L59:
	.word	.LC0
	.word	.LC4
	.size	t_cond, .-t_cond
	.p2align 2,,3
	.global	t_arr
	.thumb_func
	.type	t_arr, %function
t_arr:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	END
	ldr	r3, .L63
	adds	r2, r4, r0
	ldrh	r1, [r3]
	strh	r1, [r4, r0]
	ldrb	r3, [r3, #2]
#if !(BAD == 2)
	strb	r3, [r2, #2]
#endif
	pop	{r4, pc}
.L64:
	.align	2
.L63:
	.word	.LC1
	.size	t_arr, .-t_arr
	.p2align 2,,3
	.global	t_other
	.thumb_func
	.type	t_other, %function
t_other:
	push	{r4, lr}
	sub	sp, sp, #8
	mov	r4, r0
	str	r1, [sp, #4]
	bl	strlen
	END
	ldr	r3, .L67
	mov	r2, r0
	ldrh	r1, [r3]
	ldrb	r3, [r3, #2]
	strh	r1, [r4, r2]
	add	ip, r4, r0
	ldr	r0, [sp, #4]
#if !(BAD == 2)
	strb	r3, [ip, #2]
#endif
	add	sp, sp, #8
	pop	{r4, lr}
#if BAD == 8
	adds	r0, r2, #2
	bx	lr
#else
	b	strlen
#endif
.L68:
	.align	2
.L67:
	.word	.LC1
	.size	t_other, .-t_other
	.p2align 2,,3
	.global	t_cut
	.thumb_func
	.type	t_cut, %function
t_cut:
	push	{r4, lr}
	sub	sp, sp, #32
	mov	r1, r0
	mov	r0, sp
	bl	strcpy
	mov	r0, sp
	bl	strlen
	END
#if BAD == 8
	mov	r4, r0
#endif
	ldr	r3, .L71
	add	r2, sp, r0
	ldrh	r1, [r3]
	strh	r1, [sp, r0]
	ldrb	r1, [r3, #2]
#if !(BAD == 2)
	strb	r1, [r2, #2]
#endif
	movs	r3, #0
	mov	r0, sp
	strb	r3, [sp, #1]
#if BAD == 8
	movs	r0, #1
	cmp	r4, #2
	it	cs
	movcs	r0, #77
#else
	bl	strlen
#endif
	add	sp, sp, #32
	pop	{r4, pc}
.L72:
	.align	2
.L71:
	.word	.LC1
	.size	t_cut, .-t_cut
	.p2align 2,,3
	.global	t_cuts
	.thumb_func
	.type	t_cuts, %function
t_cuts:
	push	{r4, lr}
	mov	r4, r0
	bl	strlen
	END
	ldr	r3, .L75
	adds	r2, r4, r0
	ldrh	r1, [r3]
	strh	r1, [r4, r0]
	ldrb	r1, [r3, #2]
#if !(BAD == 2)
	strb	r1, [r2, #2]
#endif
	movs	r3, #0
	strb	r3, [r4, #1]
#if BAD == 8
	subs	r2, r2, r4
	movs	r0, #1
	cmp	r2, #2
	it	cs
	movcs	r0, #77
	pop	{r4, pc}
#else
	mov	r0, r4
	pop	{r4, lr}
	b	strlen
#endif
.L76:
	.align	2
.L75:
	.word	.LC1
	.size	t_cuts, .-t_cuts
	.p2align 2,,3
	.global	t_empty
	.thumb_func
	.type	t_empty, %function
t_empty:
#if BAD == 9
	movs	r3, #0
	strb	r3, [r0]
#endif
	bx	lr
	.size	t_empty, .-t_empty
	.p2align 2,,3
	.global	t_var
	.thumb_func
	.type	t_var, %function
t_var:
#if BAD == 7
	push	{r4, lr}
	bl	strlen
	pop	{r4, pc}
#else
	b	strcat
#endif
	.size	t_var, .-t_var
