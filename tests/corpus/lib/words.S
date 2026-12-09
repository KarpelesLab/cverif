/* The run-time ABI's __aeabi_memclr4 and __aeabi_memcpy4 storing a word at a time (#134:
 * Rust's compiler_builtins gives them so), which is right only for word-aligned blocks: a
 * word access at an address that is not a multiple of 4 faults on ARMv6-M, and on every
 * M-profile core for LDM / STM.  MUTANT 2: __aeabi_memclr4 stores a word where three bytes
 * are left (one byte too many); MUTANT 3: __aeabi_memcpy4's byte tail reads one source byte
 * for every destination byte. */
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
1:	cmp	r2, #3
	bls	2f
	ldmia	r1!, {r3}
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
