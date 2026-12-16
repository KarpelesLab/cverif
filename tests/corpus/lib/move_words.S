/* A reduced version of the backward word loop in Rust's compiler_builtins.
 * The pointers must be word aligned. The length need not be. */
	.syntax unified
	.thumb
	.text
	.global __aeabi_memmove4
	.type __aeabi_memmove4, %function
	.thumb_func
__aeabi_memmove4:
	subs	r3, r0, r1
	cmp	r3, r2
	blo	.Lback
.Lforward:
	cbz	r2, .Ldone
	ldrb	r3, [r1], #1
	strb	r3, [r0], #1
	subs	r2, #1
	b	.Lforward
.Lback:
	add	r0, r2
	add	r1, r2
	push	{r4, r5, r6}
	/* Copy the tail, keeping its negative length in r3. */
	and	r3, r0, #3
	sub	r2, r3
	neg	r3, r3
	movs	r4, #0
.Ltail:
	cmp	r4, r3
	beq	.Lwords
	subs	r4, #1
	ldrb	r5, [r1, r4]
	strb	r5, [r0, r4]
	b	.Ltail
.Lwords:
	cmp	r2, #8
	blo	.Lrest
	add	r4, r0, r3
	add	r5, r1, r3
	ldr	r6, [r5, #-4]
	str	r6, [r4, #-4]
	ldr	r6, [r5, #-8]
	str	r6, [r4, #-8]
	subs	r0, #8
#ifdef MUTANT
	subs	r1, #4
#else
	subs	r1, #8
#endif
	subs	r2, #8
	b	.Lwords
.Lrest:
	pop	{r4, r5, r6}
	add	r0, r3
	add	r1, r3
.Lbytes:
	cbz	r2, .Ldone
	ldrb	r3, [r1, #-1]!
	strb	r3, [r0, #-1]!
	subs	r2, #1
	b	.Lbytes
.Ldone:
	bx	lr
	.size __aeabi_memmove4, .-__aeabi_memmove4
