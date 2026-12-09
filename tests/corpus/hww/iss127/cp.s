@ cp.s
	.syntax unified
	.cpu cortex-m4
	.thumb
	.section .text.compute_pubkey,"ax",%progbits
	.align 1
	.thumb_func
	.global compute_pubkey
	.type compute_pubkey, %function
compute_pubkey:
	push	{r4, r5, r6, r7, r8, r9, sl, fp, lr}
	sub	sp, #20
	add	r7, sp, #0
	mov	r9, r2
	ldr	r2, [r7, #56]
	str	r2, [r7, #4]
	ldr	r2, .Lguard
	mov	r6, r1
	ldr	r2, [r2, #0]
	str	r2, [r7, #12]
	mov.w	r2, #0
	mov	r5, r0
	cbz	r0, .Lfalse
	cbnz	r1, .Lchk
.Lfalse:
	movs	r0, #0
.Lret:
	ldr	r3, .Lguard
	ldr	r2, [r3, #0]
	ldr	r3, [r7, #12]
	eors	r2, r3
	mov.w	r3, #0
	beq.n	.Lout
	bl	__stack_chk_fail
.Lchk:
	cmp	r0, r1
	bhi.n	.Lfalse
	movs	r2, #1
	lsls	r2, r1
	subs	r2, #1
	and.w	r8, r3, r2
	mov	r4, r8
	movs	r3, #0
.Lpop:
	cbnz	r4, .Lpopbody
	cmp	r5, r3
	bne.n	.Lfalse
	mov	r3, sp
	sub.w	r3, r3, r5, lsl #5
	mov	sp, r3
	mov	fp, sp
	mov	sl, r4
.Lloop:
	asr.w	r2, r8, r4
	lsls	r3, r2, #31
	bpl.n	.Lnext
	add.w	r0, fp, sl, lsl #5
	ldr.w	r1, [r9, r4, lsl #2]
	movs	r2, #32
	bl	memcpy
	add.w	sl, sl, #1
.Lnext:
	adds	r4, #1
	cmp	r6, r4
	bgt.n	.Lloop
	ldr	r0, [r7, #4]
	mov	r2, r5
	mov	r1, fp
	bl	ed25519_cosi_combine_publickeys
	cmp	r0, #0
	bne.n	.Lfalse
	mov.w	r0, #2863311530
	b.n	.Lret
.Lpopbody:
	lsls	r2, r4, #31
	it	mi
	addmi	r3, #1
	lsrs	r4, r4, #1
	b.n	.Lpop
.Lout:
	adds	r7, #20
	mov	sp, r7
	pop	{r4, r5, r6, r7, r8, r9, sl, fp, pc}
	.align 2
.Lguard:
	.word	__stack_chk_guard
	.size compute_pubkey, .-compute_pubkey

	.section .text.check_sig,"ax",%progbits
	.align 1
	.global check_sig
	.thumb_func
	.type check_sig, %function
check_sig:
	@ check_sig(hdr, key_m, key_n, keys): compute_pubkey(key_m, key_n, keys, hdr[959], pub)
	push	{r4, lr}
	sub	sp, #40
	add	r4, sp, #8
	str	r4, [sp]
	ldrb.w	ip, [r0, #959]
	mov	r0, r1
	mov	r1, r2
	mov	r2, r3
	mov	r3, ip
	bl	compute_pubkey
	add	sp, #40
	pop	{r4, pc}
	.size check_sig, .-check_sig
