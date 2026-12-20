/* The run-time ABI's __aeabi_memclr4 and __aeabi_memcpy4 storing a word at a time (#134:
 * Rust's compiler_builtins gives them so), which is right only for word-aligned blocks: a
 * word access at an address that is not a multiple of 4 faults on ARMv6-M, and on every
 * M-profile core for LDM / STM.  MUTANT 2: __aeabi_memclr4 stores a word where three bytes
 * are left (one byte too many); MUTANT 3: __aeabi_memcpy4's byte tail reads one source byte
 * for every destination byte; MUTANT 4 (ARMv7-M): __aeabi_memcpy4 copies as it should, but
 * once its word loop has stored 1024 bytes or more, each iteration takes one more
 * instruction where the word copied is odd (a time that depends on the bytes, past the
 * paths a bounded exploration reaches). */
	.syntax unified
	.thumb
	.text

	.global __aeabi_memclr4
	.type __aeabi_memclr4, %function
	.thumb_func
__aeabi_memclr4:
	movs	r2, #0
1:
#if MUTANT == 2
	cmp	r1, #2
#else
	cmp	r1, #3
#endif
	bls	2f
	stmia	r0!, {r2}
	subs	r1, #4
	b	1b
2:	cmp	r1, #0
	beq	3f
	strb	r2, [r0]
	adds	r0, #1
	subs	r1, #1
	b	2b
3:	bx	lr
	.size __aeabi_memclr4, .-__aeabi_memclr4

	.global __aeabi_memcpy4
	.type __aeabi_memcpy4, %function
	.thumb_func
__aeabi_memcpy4:
#ifdef AHEAD
	/* Keep the next source word across iterations, as on Thumbv6-M.
	 * The mutants corrupt the first arrival, back edge or tail. */
	cmp	r2, #8
	blo	6f
	sub	sp, #4
#if AHEAD == 1
	ldr	r3, [r1, #4]
#else
	ldr	r3, [r1]
#endif
	str	r3, [sp]
5:	ldr	r3, [sp]
	stmia	r0!, {r3}
	ldr	r3, [r1, #4]
	stmia	r0!, {r3}
	adds	r1, #8
	subs	r2, #8
	cmp	r2, #8
	blo	8f
#if AHEAD == 2
	ldr	r3, [r1, #4]
#else
	ldr	r3, [r1]
#endif
	str	r3, [sp]
	b	5b
8:	add	sp, #4
#if AHEAD == 3
	cmp	r2, #1
	beq	3f		/* Drop a one-byte tail after the word loop. */
#endif
6:
#elif defined(SPILL)
	/* Like the Rust 1.95 unrolled copy, the two paths to this loop
	 * leave its temporary word uninitialized. */
	sub	sp, #4
	add.w	r12, r0, #1024
	cmp	r2, #8
	blo	6f
	tst	r2, #4
	beq	5f
	ldmia	r1!, {r3}
	stmia	r0!, {r3}
	subs	r2, #4
5:	ldmia	r1!, {r3}
#if SPILL == 1
	ldr	r3, [sp]	/* Read before writing the first word. */
#elif SPILL == 2
	cmp	r0, r12
	beq	8f		/* Use a stale value after 1024 bytes. */
#endif
	str	r3, [sp]
8:	ldr	r3, [sp]
	stmia	r0!, {r3}
	ldmia	r1!, {r3}
	stmia	r0!, {r3}
	subs	r2, #8
	cmp	r2, #8
	bhs	5b
6:	add	sp, #4
#endif
#if MUTANT == 4
	mov	r12, r0
#endif
1:	cmp	r2, #3
	bls	2f
#if MUTANT == 4
	sub.w	r3, r0, r12
	cmp.w	r3, #1024
	ldmia	r1!, {r3}
	bcc.n	9f
	tst.w	r3, #1
	beq.n	9f
	nop
9:
#else
	ldmia	r1!, {r3}
#endif
	stmia	r0!, {r3}
	subs	r2, #4
	b	1b
2:	cmp	r2, #0
	beq	3f
	ldrb	r3, [r1]
	strb	r3, [r0]
	adds	r0, #1
#if MUTANT != 3
	adds	r1, #1
#endif
	subs	r2, #1
	b	2b
3:	bx	lr
	.size __aeabi_memcpy4, .-__aeabi_memcpy4

/* A function with no source, called between a word routine and a read (words_use.c):
 * to the caller's comparison, a call that may not return. */
	.global stop
	.type stop, %function
	.thumb_func
stop:
	bx	lr
	.size stop, .-stop
