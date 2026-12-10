/* Rust's compiler_builtins 64-bit division as rustc nightly builds it for thumbv7em-none-eabi
 * with frame pointers at opt-level "z" (#135: the Trezor Safe 3 bootloader 2.1.18, whose image
 * these instructions are copied from, in the routines' own order and layout):
 * `__aeabi_uldivmod` and `__aeabi_ldivmod` call `__udivmoddi4` / `__divmoddi4`, weak wrappers
 * tail-jumping to the mangled routines; those call `u64_div_rem`, which divides with `udiv`
 * where the dividend's high word is zero, by two 16-bit steps where the divisor is below 2^16,
 * and otherwise by shift-and-subtract loops on the divisor shifted with `__aeabi_llsl`, the
 * last step a `udiv` where the remainder's high word becomes zero.
 * MUTANT 1: `__aeabi_uldivmod` returns the remainder plus one;
 * MUTANT 2: the quotient's high word is 0 instead of 1 where the dividend's high word equals
 *           the divisor (below 2^32);
 * MUTANT 3: `__divmoddi4` does not negate the quotient for a divisor in [-2^32, -1];
 * MUTANT 4: `__aeabi_uldivmod` stores the remainder at 0x20000000, outside its frame;
 * MUTANT 5: `__divmoddi4` takes a negative divisor's magnitude with a high word one too small;
 * MUTANT 6: `__divmoddi4` divides a dividend's magnitude one too large where the divisor is
 *           negative and its magnitude below 2^16 (the 16-bit-step path);
 * MUTANT 7: `__divmoddi4` divides a dividend's magnitude one too large where the dividend is
 *           INT64_MIN. */
#ifndef MUTANT
#define MUTANT 0
#endif
	.syntax unified
	.cpu cortex-m4
	.thumb
	.text

	.global __aeabi_ldivmod
	.type __aeabi_ldivmod, %function
	.thumb_func
__aeabi_ldivmod:
	push	{r4, lr}
	sub	sp, #16
	add	r4, sp, #8
	str	r4, [sp, #0]
	bl	.L80359e2
	ldr	r2, [sp, #8]
	ldr	r3, [sp, #12]
	add	sp, #16
	pop	{r4, pc}

	.global __aeabi_uldivmod
	.type __aeabi_uldivmod, %function
	.thumb_func
__aeabi_uldivmod:
	push	{r4, lr}
	sub	sp, #16
	add	r4, sp, #8
	str	r4, [sp, #0]
	bl	.L80359f2
	ldr	r2, [sp, #8]
#if MUTANT == 1
	adds	r2, #1
#endif
	ldr	r3, [sp, #12]
	add	sp, #16
#if MUTANT == 4
	movw	ip, #0
	movt	ip, #0x2000
	str	r2, [ip]
#endif
	pop	{r4, pc}

	.type cb_u64_div_rem, %function
	.thumb_func
cb_u64_div_rem:
.L8035750:
	push	{r4, r5, r6, r7, lr}
	add	r7, sp, #12
	stmdb	sp!, {r7, r8, r9, sl, fp}
	ldrd	r9, fp, [r7, #8]
	mov	r4, r3
	mov	r8, r2
	mov	sl, r0
	cmp.w	r9, #0
	beq.n	.L80357c0
	cmp.w	fp, #0
	bne.n	.L80357c0
	cbz	r4, .L80357d4
	cmp	r4, r9
	bcs.n	.L8035834
	clz	r0, r4
	clz	r1, r9
	mov	r5, sl
	subs	r0, r1, r0
	mov	r1, fp
	add.w	sl, r0, #32
	mov	r0, r9
	it	eq
	moveq.w	sl, #31
	bl	.L8035a32
	and.w	r2, sl, #31
	movs	r3, #1
	mov	sl, r5
	lsls	r3, r2
	movs	r2, #0
.L803579e:
	subs.w	r5, r8, r0
	sbc.w	r6, r4, r1
	cmp	r6, #0
	bmi.n	.L80357b4
	orr.w	r2, r2, r3
	beq.n	.L8035846
	mov	r8, r5
	mov	r4, r6
.L80357b4:
	lsrs.w	r1, r1, #1
	mov.w	r0, r0, rrx
	lsrs	r3, r3, #1
	b.n	.L803579e
.L80357c0:
	cbz	r4, .L80357cc
	subs.w	r0, r8, r9
	sbcs.w	r0, r4, fp
	bcs.n	.L80357e4
.L80357cc:
	movs	r2, #0
	mov.w	ip, #0
	b.n	.L8035856
.L80357d4:
	udiv	r2, r8, r9
	mov.w	ip, #0
	movs	r4, #0
	mls	r8, r2, r9, r8
	b.n	.L8035856
.L80357e4:
	clz	r0, r4
	clz	r1, fp
	subs	r5, r1, r0
	mov	r0, r9
	mov	r1, fp
	and.w	r2, r5, #63
	bl	.L80359a6
	and.w	r2, r5, #31
	movs	r3, #1
	lsls	r3, r2
	movs	r2, #0
.L8035804:
	subs.w	r5, r8, r0
	sbcs.w	r6, r4, r1
	bmi.n	.L803581e
	orrs	r2, r3
	subs.w	r4, r5, r9
	sbcs.w	r4, r6, fp
	bcc.n	.L803582a
	mov	r8, r5
	mov	r4, r6
.L803581e:
	lsrs.w	r1, r1, #1
	mov.w	r0, r0, rrx
	lsrs	r3, r3, #1
	b.n	.L8035804
.L803582a:
	mov.w	ip, #0
	mov	r8, r5
	mov	r4, r6
	b.n	.L8035856
.L8035834:
	bne.n	.L8035864
	udiv	r2, r8, r4
#if MUTANT == 2
	mov.w	ip, #0
#else
	mov.w	ip, #1
#endif
	mls	r8, r2, r4, r8
	movs	r4, #0
	b.n	.L8035856
.L8035846:
	udiv	r0, r5, r9
	movs	r4, #0
	mov.w	ip, #0
.L8035850:
	mls	r8, r0, r9, r5
	orrs	r2, r0
.L8035856:
	strd	r2, ip, [sl]
	strd	r8, r4, [sl, #8]
	ldmia.w	sp!, {r3, r8, r9, sl, fp}
	pop	{r4, r5, r6, r7, pc}
.L8035864:
	udiv	ip, r4, r9
	cmp.w	r9, #0x10000
	mls	r4, ip, r9, r4
	bcs.n	.L803589c
	lsls	r0, r4, #16
	movs	r4, #0
	orr.w	r0, r0, r8, lsr #16
	udiv	r0, r0, r9
	mul.w	r1, r0, r9
	orr.w	ip, ip, r0, lsr #16
	rsb	r1, r1, r8, lsr #16
	pkhbt	r1, r8, r1, lsl #16
	udiv	r2, r1, r9
	mls	r8, r2, r9, r1
	orr.w	r2, r2, r0, lsl #16
	b.n	.L8035856
.L803589c:
	subs.w	r0, r8, r9
	sbcs.w	r0, r4, fp
	bcs.n	.L80358aa
	movs	r2, #0
	b.n	.L8035856
.L80358aa:
	mov.w	r0, fp, lsl #31
	mov.w	r3, r9, lsl #31
	mov.w	r6, #0x80000000
	movs	r2, #0
	orr.w	r1, r0, r9, lsr #1
.L80358bc:
	subs.w	r5, r8, r3
	sbc.w	r0, r4, r1
	cmp	r0, #0
	bmi.n	.L80358d2
	orr.w	r2, r2, r6
	beq.n	.L80358de
	mov	r8, r5
	mov	r4, r0
.L80358d2:
	lsrs.w	r1, r1, #1
	mov.w	r3, r3, rrx
	lsrs	r6, r6, #1
	b.n	.L80358bc
.L80358de:
	udiv	r0, r5, r9
	movs	r4, #0
	b.n	.L8035850

	.type cb_divmoddi4, %function
	.thumb_func
cb_divmoddi4:
.L80358e6:
	push	{r4, r5, r6, r7, lr}
	add	r7, sp, #12
	str.w	fp, [sp, #-4]!
	sub	sp, #16
	ldr	r6, [r7, #8]
	mov	r4, r3
	mov	r5, r1
	eor.w	r0, r0, r5, asr #31
	eor.w	r2, r2, r4, asr #31
	ldrd	r1, r3, [r6]
	subs.w	r0, r0, r5, asr #31
	strd	r1, r3, [sp, #8]
	add	r1, sp, #8
	eor.w	r3, r4, r4, asr #31
	str	r1, [sp, #0]
	eor.w	r1, r5, r5, asr #31
	sbc.w	r1, r1, r5, asr #31
	subs.w	r2, r2, r4, asr #31
#if MUTANT == 5
	sbc.w	r3, r3, #0
#else
	sbc.w	r3, r3, r4, asr #31
#endif
#if MUTANT == 6
	cmp	r4, #0
	bpl.n	1f
	cmp	r3, #0
	bne.n	1f
	cmp.w	r2, #0x10000
	bcs.n	1f
	adds	r0, #1
1:
#endif
#if MUTANT == 7
	cmp.w	r1, #0x80000000
	bne.n	1f
	cmp	r0, #0
	bne.n	1f
	adds	r0, #1
1:
#endif
	bl	.L803595a
	ldrd	r3, r2, [sp, #8]
	cmp	r5, #0
	bmi.n	.L8035946
	cmp.w	r4, #0xffffffff
	strd	r3, r2, [r6]
#if MUTANT == 3
	bge.n	.L8035940
#else
	bgt.n	.L8035940
#endif
.L8035938:
	movs	r2, #0
	negs	r0, r0
	sbc.w	r1, r2, r1
.L8035940:
	add	sp, #16
	b.w	.L8035a52
.L8035946:
	negs	r3, r3
	mov.w	r5, #0
	sbc.w	r2, r5, r2
	cmp	r4, #0
	strd	r3, r2, [r6]
	bpl.n	.L8035938
	b.n	.L8035940

	.type cb_udivmoddi4, %function
	.thumb_func
cb_udivmoddi4:
.L803595a:
	push	{r4, r6, r7, lr}
	add	r7, sp, #8
	sub	sp, #24
	mov	r4, r0
	strd	r2, r3, [sp]
	add	r0, sp, #8
	bl	.L8035a44
	ldr	r2, [r7, #8]
	ldrd	r0, r1, [sp, #8]
	cbz	r2, .L803597c
	ldrd	r3, r4, [sp, #16]
	strd	r3, r4, [r2]
.L803597c:
	add	sp, #24
	pop	{r4, r6, r7, pc}

	.type cb_ashldi3, %function
	.thumb_func
cb_ashldi3:
.L8035980:
	push	{r7, lr}
	mov	r7, sp
	lsls	r3, r2, #26
	bmi.n	.L803599a
	cbz	r2, .L8035998
	bl	.L8035a38
	lsls	r1, r3
	lsr.w	r2, r0, r2
	lsls	r0, r3
	orrs	r1, r2
.L8035998:
	pop	{r7, pc}
.L803599a:
	and.w	r1, r2, #31
	lsl.w	r1, r0, r1
	movs	r0, #0
	pop	{r7, pc}

	.global __aeabi_llsl
	.type __aeabi_llsl, %function
	.thumb_func
__aeabi_llsl:
.L80359a6:
	push	{r7, lr}
	mov	r7, sp
	ldmia.w	sp!, {r7, lr}
	b.w	.L8035980

	.global __divmoddi4
	.type __divmoddi4, %function
	.thumb_func
__divmoddi4:
.L80359e2:
	push	{r4, r6, r7, lr}
	add	r7, sp, #8
	ldr	r4, [r7, #8]
	str	r4, [r7, #8]
	ldmia.w	sp!, {r4, r6, r7, lr}
	b.w	.L80358e6

	.global __udivmoddi4
	.type __udivmoddi4, %function
	.thumb_func
__udivmoddi4:
.L80359f2:
	push	{r4, r6, r7, lr}
	add	r7, sp, #8
	ldr	r4, [r7, #8]
	str	r4, [r7, #8]
	ldmia.w	sp!, {r4, r6, r7, lr}
	b.w	.L803595a

	.type OUTLINED_FUNCTION_168, %function
	.thumb_func
OUTLINED_FUNCTION_168:
.L8035a32:
	mov	r2, sl
	b.w	.L80359a6

	.type OUTLINED_FUNCTION_255, %function
	.thumb_func
OUTLINED_FUNCTION_255:
.L8035a38:
	and.w	r3, r2, #31
	negs	r2, r2
	and.w	r2, r2, #31
	bx	lr

	.type OUTLINED_FUNCTION_317, %function
	.thumb_func
OUTLINED_FUNCTION_317:
.L8035a44:
	mov	r3, r1
	mov	r2, r4
	b.w	.L8035750

	.type OUTLINED_FUNCTION_334, %function
	.thumb_func
OUTLINED_FUNCTION_334:
	ldr.w	fp, [sp], #4
	pop	{r4, r5, r6, r7, pc}

	.type OUTLINED_FUNCTION_371, %function
	.thumb_func
OUTLINED_FUNCTION_371:
.L8035a52:
	ldr.w	fp, [sp], #4
	pop	{r4, r5, r6, r7, pc}

