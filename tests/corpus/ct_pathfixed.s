@ `f` of ct_pathfixed.c, hand-written as GCC compiled it (#112); MUTANT (--defsym) 1 is the
@ mutant of the source's MUTANT 1.
	.syntax unified
	.thumb
	.text
	.global f
	.type f, %function
	.thumb_func
f:
	push	{r3, r4, r5, r6, lr}
	mov	r6, r0
	mov	r4, r1
	bl	valid
	subs	r5, r0, #1
.if MUTANT == 0
	it	ne
	movne	r5, #-1
	cmp	r5, #0
	bne	1f
.else
	cmp	r5, #0
	beq	1f
.endif
	mov	r2, r6
	mov	r1, r5		@ `result`, 0 on this path (MUTANT 0), as the NULL
	mov	r0, r4
	bl	get
	subs	r5, r0, #1
	it	ne
	movne	r5, #-1
1:	mov	r0, r5
	pop	{r3, r4, r5, r6, pc}
	.size f, .-f
