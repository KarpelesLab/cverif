/* `strncpy` as the C libraries give it (#135).  VARIANT 0: newlib's for ARMv7E-M at -O2
 * (libc.a of arm-none-eabi), which copies a word at a time while both blocks are aligned,
 * at least 4 bytes are left and the word holds no zero byte, then a byte at a time up to
 * the terminator, then pads with zeros.  VARIANT 1: newlib-nano's (the Trezor Safe 3
 * bootloader's), a byte at a time.
 * MUTANT 1 (word): the zero-byte test of a word looks at bytes 0 and 2 only (the mask is
 * 0x00800080), so a word whose terminator is its byte 1 or 3 is copied as a word and the
 * bytes after it are not padded;
 * MUTANT 2 (word): the word loop goes on while 3 bytes are left (the bound is 2), so it
 * stores a word past the block;
 * MUTANT 3 (word): the padding stops one byte short;
 * MUTANT 4 (byte): the padding goes one byte too far;
 * MUTANT 5 (byte): the count is not tested before the first byte (n = 0 copies a byte);
 * MUTANT 6 (byte): the copy stops after 100 bytes as at a terminator, and pads from there
 * (only a string of 100 bytes or more is copied wrong: beyond what a comparison with a
 * byte loop reaches, so it is the contract's proof that must reject it). */
	.syntax unified
	.cpu cortex-m4
	.thumb
	.text

	.global strncpy
	.type strncpy, %function
	.thumb_func
strncpy:
#if VARIANT == 0
	push	{r4, lr}
	mov	r4, r0
	orrs	r0, r1
	lsls	r3, r0, #30
	bne.n	1f
#if MUTANT == 2
	cmp	r2, #2
#else
	cmp	r2, #3
#endif
	bhi.n	.Lwords
1:	mov	ip, r4
.Lbytes:
	add.w	lr, r1, #4294967295
	b.n	3f
2:	ldrb.w	r1, [lr, #1]!
	strb.w	r1, [r3], #1
	subs	r0, r2, #1
	cbz	r1, .Lpad
	mov	ip, r3
	mov	r2, r0
3:	mov	r3, ip
	cmp	r2, #0
	bne.n	2b
4:	mov	r0, r4
	pop	{r4, pc}
.Lpad:
#if MUTANT == 3
	subs	r2, #1
#endif
	add	ip, r2
	cmp	r0, #0
	beq.n	4b
5:	strb.w	r1, [r3], #1
	cmp	r3, ip
	bne.n	5b
	mov	r0, r4
	pop	{r4, pc}
.Lwords:
	mov	r3, r1
	mov	ip, r4
6:	ldr	r0, [r3, #0]
	mov	r1, r3
	sub.w	r3, r0, #16843009
	bic.w	r3, r3, r0
#if MUTANT == 1
	tst.w	r3, #8388736
#else
	tst.w	r3, #2155905152
#endif
	add.w	r3, r1, #4
	bne.n	.Lbytes
	subs	r2, #4
#if MUTANT == 2
	cmp	r2, #2
#else
	cmp	r2, #3
#endif
	str.w	r0, [ip], #4
	bhi.n	6b
	mov	r1, r3
	b.n	.Lbytes
#else
	push	{r4, lr}
	subs	r1, #1
	mov	r3, r0
1:
#if MUTANT != 5
	cbz	r2, 2f
#endif
	ldrb.w	r4, [r1, #1]!
	strb.w	r4, [r3], #1
	subs	r2, #1
#if MUTANT == 6
	cbz	r4, 2f
	subs	r4, r3, r0
	cmp	r4, #100
	bcc.n	1b
#else
	cmp	r4, #0
	bne.n	1b
#endif
2:	add	r2, r3
#if MUTANT == 4
	adds	r2, #1
#endif
	movs	r1, #0
3:	cmp	r3, r2
	bne.n	4f
	pop	{r4, pc}
4:	strb.w	r1, [r3], #1
	b.n	3b
#endif
	.size strncpy, .-strncpy
