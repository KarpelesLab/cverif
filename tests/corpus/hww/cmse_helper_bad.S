/* libgcc's __gnu_cmse_nonsecure_call (cmse_nonsecure_call.S, GCC 16, no floating-point unit)
 * with one change, MUTANT:
 *   1  r9 is not cleared: the non-secure code finds the caller's r9;
 *   2  the flags are not set from r4: they hold the caller's last comparison;
 *   3  r3 is cleared: the non-secure code is not given the caller's fourth argument;
 *   4  r9 is not saved and restored: the caller finds it changed. */
	.syntax unified
	.thumb
	.text
	.global __gnu_cmse_nonsecure_call
	.type __gnu_cmse_nonsecure_call, %function
	.thumb_func
__gnu_cmse_nonsecure_call:
#if defined(__ARM_ARCH_8M_MAIN__)
#if MUTANT == 4
	push	{r5, r6, r7, r8, sl, fp, lr}
#else
	push	{r5, r6, r7, r8, r9, sl, fp, lr}
#endif
	mov	r7, r4
	mov	r8, r4
#if MUTANT != 1
	mov	r9, r4
#endif
	mov	sl, r4
	mov	fp, r4
	mov	ip, r4
	sub	sp, sp, #0x88
	vlstm	sp
#if MUTANT != 2
	msr	APSR_nzcvq, r4
#endif
	mov	r5, r4
	mov	r6, r4
#if MUTANT == 3
	movs	r3, #0
#endif
	blxns	r4
	vlldm	sp
	add	sp, sp, #0x88
#if MUTANT == 4
	pop	{r5, r6, r7, r8, sl, fp, pc}
#else
	pop	{r5, r6, r7, r8, r9, sl, fp, pc}
#endif
#else
	push	{r5, r6, r7, lr}
	mov	r5, r8
	mov	r6, r9
	mov	r7, sl
	push	{r5, r6, r7}
	mov	r5, fp
	push	{r5}
	mov	r5, r4
	mov	r6, r4
	mov	r7, r4
	mov	r8, r4
#if MUTANT != 1
	mov	r9, r4
#endif
	mov	sl, r4
	mov	fp, r4
	mov	ip, r4
#if MUTANT != 2
	msr	APSR_nzcvq, r4
#endif
#if MUTANT == 3
	movs	r3, #0
#endif
	blxns	r4
	pop	{r5}
	mov	fp, r5
	pop	{r5, r6, r7}
	mov	sl, r7
#if MUTANT != 4
	mov	r9, r6
#endif
	mov	r8, r5
	pop	{r5, r6, r7, pc}
#endif
	.size __gnu_cmse_nonsecure_call, .-__gnu_cmse_nonsecure_call
