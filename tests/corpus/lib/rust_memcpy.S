/* Rust's compiler_builtins `memcpy` as rustc nightly builds it for thumbv7em-none-eabihf
 * with frame pointers at opt-level "z" (#135: the Trezor Safe 3 bootloader 2.1.18), behind
 * the 12-byte weak wrappers `memcpy` and `__aeabi_memcpy` tail-jumping to it.  Blocks of 16
 * bytes or more: the destination is aligned a byte at a time; a source then aligned is
 * copied a word at a time; a misaligned one (offset 1, 2 or 3 in its word) has its first
 * partial word built byte by byte in a stack buffer, then each destination word is the last
 * source word loaded shifted right by 8, 16 or 24 bits ORed with the next one shifted left
 * by the rest, and the last partial word is built in the buffer again; the tail a byte at a
 * time.
 * MUTANT 1: the misaligned loop shifts the next word by one byte too few (the shift's mask
 * is 16 where it is 24: offset 1 combines the words wrong);
 * MUTANT 2: the misaligned loop ORs the new word unshifted with the last one shifted;
 * MUTANT 3: the aligned word loop stops a word early (its bound is a word lower);
 * MUTANT 4: the first partial word is built with its odd byte one place too low in the
 * buffer (where the loop's first word is shifted out: the first word stored is wrong);
 * MUTANT 5: copies as memcpy does, but once the aligned word loop has stored 1024 bytes or
 * more, each iteration takes one more instruction where the word copied is odd (#180: a
 * time that depends on the bytes, past the paths a bounded exploration reaches). */
	.syntax unified
	.cpu cortex-m4
	.thumb
	.text

	.weak memcpy
	.type memcpy, %function
	.thumb_func
memcpy:
	push	{r7, lr}
	mov	r7, sp
	ldmia.w	sp!, {r7, lr}
	b.w	_RNvNtCs_17compiler_builtins3mem6memcpy
	.size memcpy, .-memcpy

	.weak __aeabi_memcpy
	.type __aeabi_memcpy, %function
	.thumb_func
__aeabi_memcpy:
	push	{r7, lr}
	mov	r7, sp
	ldmia.w	sp!, {r7, lr}
	b.w	_RNvNtCs_17compiler_builtins3mem6memcpy
	.size __aeabi_memcpy, .-__aeabi_memcpy

	.global _RNvNtCs_17compiler_builtins3mem6memcpy
	.type _RNvNtCs_17compiler_builtins3mem6memcpy, %function
	.thumb_func
_RNvNtCs_17compiler_builtins3mem6memcpy:
	push	{r4, r5, r6, r7, lr}
	add	r7, sp, #12
	stmdb	sp!, {r3, r4, r5, r6, r7, r8, r9, sl, fp}
	mov	lr, r0
	cmp	r2, #16
	bcc.n	.Lsmall
	rsb	r0, lr, #0
	mov	r3, r1
	mov	r4, lr
	and.w	fp, r0, #3
	add.w	r5, lr, fp
.Lalign:
	cmp	r4, r5
	bcs.n	.Laligned
	ldrb.w	r0, [r3], #1
	strb.w	r0, [r4], #1
	b.n	.Lalign
.Lsmall:
	mov	r3, lr
	b.n	.Ltail
.Laligned:
	sub.w	r4, r2, fp
	add.w	r8, r1, fp
	bic.w	r6, r4, #3
#if MUTANT == 3
	subs	r6, #4
#endif
	adds	r3, r5, r6
	ands.w	r2, r8, #3
	beq.n	.Lwords
	strd	r6, r4, [sp]
	movs	r6, #0
	rsb	r4, r2, #4
	str	r6, [sp, #16]
	add	r0, sp, #16
	adds	r5, r0, r2
	lsls	r0, r4, #31
	beq.n	1f
	ldrb.w	r0, [r8]
	movs	r6, #1
#if MUTANT == 4
	strb	r0, [r5, #-1]
#else
	strb	r0, [r5, #0]
#endif
1:	negs	r0, r2
	mov.w	r9, r2, lsl #3
	lsls	r2, r4, #30
	itt	mi
	ldrhmi.w r2, [r8, r6]
	strhmi	r2, [r5, r6]
	adds	r5, r1, r0
	rsb	r0, r9, #0
	ldr	r1, [sp, #16]
#if MUTANT == 1
	and.w	ip, r0, #16
#else
	and.w	ip, r0, #24
#endif
	mov	r0, lr
.Lshift:
	add.w	r2, r0, fp
	add.w	r4, r5, fp
	adds	r6, r2, #4
	cmp	r6, r3
	lsr.w	r6, r1, r9
	bcs.n	.Llast
	ldr	r1, [r4, #4]
	adds	r0, #4
	adds	r5, #4
#if MUTANT == 2
	mov	r4, r1
#else
	lsl.w	r4, r1, ip
#endif
	orrs	r4, r6
	str	r4, [r2, #0]
	b.n	.Lshift
.Llast:
	mov.w	r9, #0
	movs.w	r1, r8, lsl #30
	strb.w	r9, [sp, #12]
	strb.w	r9, [r7, #-38]
	bmi.n	2f
	add	r1, sp, #12
	mov.w	sl, #0
	movs	r4, #0
	b.n	3f
.Lwords:
	mov	r1, r8
4:	cmp	r5, r3
	bcs.n	.Lrest
	ldmia	r1!, {r0}
#if MUTANT == 5
	sub.w	r2, r5, lr
	cmp.w	r2, #1024
	bcc.n	9f
	lsls	r2, r0, #31
	beq.n	9f
	nop
9:
#endif
	stmia	r5!, {r0}
	b.n	4b
2:	ldrb	r1, [r4, #5]
	ldrb.w	r9, [r4, #4]
	movs	r4, #2
	mov.w	sl, r1, lsl #8
	sub.w	r1, r7, #38
	strb.w	r9, [sp, #12]
3:	movs.w	r2, r8, lsl #31
	bne.n	5f
	movs	r1, #0
	b.n	6f
5:	add.w	r2, r4, fp
	add	r2, r5
	ldrb	r2, [r2, #4]
	strb	r2, [r1, #0]
	ldrb.w	r1, [r7, #-38]
	ldrb.w	r9, [sp, #12]
	lsls	r1, r1, #16
6:	orr.w	r1, r1, sl
	ldr	r4, [sp, #4]
	orr.w	r1, r1, r9
	lsl.w	r1, r1, ip
	orrs	r1, r6
	ldr	r6, [sp, #0]
	str.w	r1, [r0, fp]
.Lrest:
	add.w	r1, r8, r6
	and.w	r2, r4, #3
.Ltail:
	add	r2, r3
7:	cmp	r3, r2
	bcs.n	8f
	ldrb.w	r0, [r1], #1
	strb.w	r0, [r3], #1
	b.n	7b
8:	mov	r0, lr
	add	sp, #20
	ldmia.w	sp!, {r8, r9, sl, fp}
	pop	{r4, r5, r6, r7, pc}
	.size _RNvNtCs_17compiler_builtins3mem6memcpy, .-_RNvNtCs_17compiler_builtins3mem6memcpy
