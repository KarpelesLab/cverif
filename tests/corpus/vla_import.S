/* import_name of vla_import.c, as gcc 16 -O2 for ARMv7-M writes it: the alloca block lies at
 * the stack pointer the function moves by the size rounded up to 8, and is live at the heads
 * of the loop that fills it and of the loop after it.  The relation of that last loop head is
 * guessed from a step of the one before, whose place of the block it takes over: the step
 * from it may assume the block aligned only because every arrival shows it to be.
 *   MUTANT 1: the size is rounded up to 4 bytes, not 8, so the block may be misaligned.
 *   MUTANT 2: the size is rounded down where it is one more than a multiple of 8, so the
 *             block is too short and the last byte lands in the frame above it.
 */
        .syntax unified
        .cpu cortex-m4
        .thumb
        .text
	.align	1
	.p2align 2,,3
	.global	import_name
	.syntax unified
	.thumb
	.thumb_func
	.type	import_name, %function
import_name:
	push	{r4, r5, r6, r7, r8, r9, r10, fp, lr}
	sub	sp, sp, #28
	mov	r9, r0
	add	r7, sp, #0
	cmp	r1, #0
	beq	.L2
	lsls	r3, r1, #30
	beq	.L29
	and	r3, r1, #15
	cmp	r3, #2
	beq	.L30
.L4:
	movs	r3, #0
	str	r3, [r7, #8]
	ldr	r3, [r1, #8]
	str	r1, [r7, #12]
	lsrs	r3, r3, #4
	str	r3, [r2]
.L7:
	ldr	fp, [r7, #12]
	ldr	r6, [fp, #4]!
	lsrs	r6, r6, #8
	add	r10, r6, #-1
	add	r8, fp, r6, lsl #2
	mov	r4, fp
.L9:
	ldr	r0, [r4, #4]!
	lsrs	r0, r0, #4
	bl	qlen
	cmp	r4, r8
	add	r10, r10, r0
	bne	.L9
#if MUTANT == 1
	add	r2, r10, #3
	bic	r2, r2, #3
#elif MUTANT == 2
	add	r2, r10, #6
	bic	r2, r2, #7
#else
	add	r2, r10, #7
	bic	r2, r2, #7
#endif
	sub	sp, sp, r2
	mov	r4, sp
	str	r8, [r7, #4]
	movs	r5, #0
	mov	r8, fp
	str	r9, [r7]
	mov	fp, sp
.L10:
	ldr	r0, [r8, #4]!
	add	r1, r7, #20
	lsrs	r0, r0, #4
	bl	qdata
	ldr	r9, [r7, #20]
	mov	r1, r0
	mov	r2, r9
	mov	r0, r4
	adds	r5, r5, #1
	bl	memcpy
	cmp	r6, r5
	add	r4, r4, r9
	beq	.L31
	mov	r3, #46
	strb	r3, [r4], #1
	b	.L10
.L29:
	ldrb	r3, [r1, #4]	@ zero_extendqisi2
	cmp	r3, #98
	bne	.L4
	ldr	r3, [r1, #12]
	lsrs	r3, r3, #4
	str	r3, [r2]
	ldr	r1, [r1, #8]
	cbnz	r1, .L32
.L2:
	movs	r1, #1
	ldr	r0, [r9, #36]
	str	r1, [r2]
	movs	r2, #0
	bl	emit_import
.L1:
	adds	r7, r7, #28
	mov	sp, r7
	pop	{r4, r5, r6, r7, r8, r9, r10, fp, pc}
.L31:
	mov	r1, r10
	mov	r0, fp
	ldrd	r9, r8, [r7]
	bl	qfrom
	movs	r2, #0
	mov	r1, r0
	ldr	r0, [r9, #36]
	bl	emit_import
	ldr	r3, [r7, #8]
	cmp	r3, #0
	beq	.L1
	cmp	r6, #1
	beq	.L1
	ldr	r4, [r7, #12]
	adds	r4, r4, #8
.L12:
	ldr	r1, [r4, #4]!
	ldr	r0, [r9, #36]
	movs	r2, #0
	lsrs	r1, r1, #4
	bl	emit_attr
	cmp	r4, r8
	bne	.L12
	adds	r7, r7, #28
	mov	sp, r7
	pop	{r4, r5, r6, r7, r8, r9, r10, fp, pc}
.L30:
	lsrs	r1, r1, #4
	str	r1, [r2]
.L6:
	ldr	r0, [r9, #36]
	movs	r2, #0
	bl	emit_import
	adds	r7, r7, #28
	mov	sp, r7
	pop	{r4, r5, r6, r7, r8, r9, r10, fp, pc}
.L32:
	and	r3, r1, #15
	cmp	r3, #2
	beq	.L33
	movs	r3, #1
	str	r1, [r7, #12]
	str	r3, [r7, #8]
	b	.L7
.L33:
	lsrs	r1, r1, #4
	b	.L6
	.size	import_name, .-import_name
