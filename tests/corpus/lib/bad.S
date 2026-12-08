/* Run-time routines that do not do what their names say (linked before the real ones).
   BAD=1: __aeabi_llsl loses the high word; BAD=2: __aeabi_uidiv returns the dividend;
   BAD=3: __gnu_thumb1_case_uqi clears a global as it dispatches; BAD=4: memcpy takes longer
   for zero bytes. */
	.syntax unified
	.thumb
	.text
#if BAD == 1
	.global __aeabi_llsl
	.thumb_func
	.type __aeabi_llsl, %function
__aeabi_llsl:
	lsls	r0, r0, r2
	movs	r1, #0
	bx	lr
	.size __aeabi_llsl, . - __aeabi_llsl
#endif
#if BAD == 2
	.global __aeabi_uidiv
	.thumb_func
	.type __aeabi_uidiv, %function
__aeabi_uidiv:
	bx	lr
	.size __aeabi_uidiv, . - __aeabi_uidiv
#endif
#if BAD == 3
/* libgcc's switch dispatcher, which also clears `g` on the way. */
	.global __gnu_thumb1_case_uqi
	.thumb_func
	.type __gnu_thumb1_case_uqi, %function
__gnu_thumb1_case_uqi:
	push	{r1, r2}
	ldr	r2, =g
	movs	r1, #0
	str	r1, [r2]
	mov	r1, lr
	lsrs	r1, r1, #1
	lsls	r1, r1, #1
	ldrb	r1, [r1, r0]
	lsls	r1, r1, #1
	add	lr, lr, r1
	pop	{r1, r2}
	bx	lr
	.ltorg
	.size __gnu_thumb1_case_uqi, . - __gnu_thumb1_case_uqi
#endif
#if BAD == 4
/* memcpy that copies what it should, taking longer for each zero byte: not constant time. */
	.global memcpy
	.thumb_func
	.type memcpy, %function
memcpy:
	push	{r4, lr}
	movs	r3, #0
1:	cmp	r3, r2
	beq	3f
	ldrb	r4, [r1, r3]
	cmp	r4, #0
	bne	2f
	nop
	nop
2:	strb	r4, [r0, r3]
	adds	r3, r3, #1
	b	1b
3:	pop	{r4, pc}
	.size memcpy, . - memcpy
#endif
