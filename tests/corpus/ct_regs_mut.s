@ `is_retryable` of ct_regs.c, with a branch on r1, which carries none of its parameters:
@ the same result, a time that depends on what the caller left in r1 (#124).
	.syntax unified
	.cpu cortex-m4
	.thumb
	.text
	.global	is_retryable
	.type	is_retryable, %function
	.thumb_func
is_retryable:
	cmp	r1, #0
	beq	1f
	nop
	nop
1:
	subs	r3, r0, #3
	cmp	r3, #8
	ittte	ls
	movwls	r0, #273
	lsrls	r0, r0, r3
	andls	r0, r0, #1
	movhi	r0, #0
	bx	lr
	.size	is_retryable, .-is_retryable
