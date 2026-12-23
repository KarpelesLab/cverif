@ paint of stripe.c as GCC 16.2.1 builds it (arm-none-eabi):
@ arm-none-eabi-gcc -mcpu=cortex-m0 -mthumb -ffreestanding -O2 -funroll-loops -S
@ (every loop unrolled eight times, its remainder of up to seven rounds run first through a
@ chain of copies; see tests/unrolled_shapes.rs)
	.cpu cortex-m0
	.arch armv6s-m
	.fpu softvfp
	.eabi_attribute 20, 1
	.eabi_attribute 21, 1
	.eabi_attribute 23, 3
	.eabi_attribute 24, 1
	.eabi_attribute 25, 1
	.eabi_attribute 26, 1
	.eabi_attribute 30, 2
	.eabi_attribute 34, 0
	.eabi_attribute 18, 4
	.file	"stripe.c"
	.text
	.align	1
	.p2align 2,,3
	.global	paint
	.syntax unified
	.code	16
	.thumb_func
	.type	paint, %function
paint:
	@ args = 0, pretend = 0, frame = 0
	@ frame_needed = 0, uses_anonymous_args = 0
	push	{r4, r5, r6, lr}
	mov	lr, r8
	movs	r6, r2
	push	{lr}
	cmp	r1, #5
	bls	.L2
	movs	r3, #3
	ands	r2, r3
	mov	ip, r2
	adds	r3, r0, r2
	cmp	r2, #0
	beq	.L3
	mvns	r5, r0
	mov	r8, r5
	movs	r2, #0
	add	r8, r8, r3
	mov	r4, r8
	movs	r5, #7
	strb	r2, [r0]
	adds	r0, r0, #1
	ands	r4, r5
	cmp	r3, r0
	bls	.L3
	cmp	r4, #0
	beq	.L4
	cmp	r4, #1
	beq	.L129
	cmp	r4, #2
	beq	.L130
	cmp	r4, #3
	beq	.L131
	cmp	r4, #4
	beq	.L132
	cmp	r4, #5
	beq	.L133
	cmp	r4, #6
	beq	.LCB43
	b	.L166	@long jump
.LCB43:
.L134:
	strb	r2, [r0]
	adds	r0, r0, #1
.L133:
	strb	r2, [r0]
	adds	r0, r0, #1
.L132:
	strb	r2, [r0]
	adds	r0, r0, #1
.L131:
	strb	r2, [r0]
	adds	r0, r0, #1
.L130:
	strb	r2, [r0]
	adds	r0, r0, #1
.L129:
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r3, r0
	bls	.L3
.L4:
	strb	r2, [r0]
	strb	r2, [r0, #1]
	strb	r2, [r0, #2]
	strb	r2, [r0, #3]
	strb	r2, [r0, #4]
	strb	r2, [r0, #5]
	strb	r2, [r0, #6]
	strb	r2, [r0, #7]
	adds	r0, r0, #8
	cmp	r3, r0
	bhi	.L4
.L3:
	mov	r0, ip
	subs	r1, r1, r0
	movs	r2, #1
	movs	r4, r1
	bics	r4, r2
	adds	r0, r3, r4
	cmp	r4, #0
	ble	.L5
	lsls	r2, r6, #29
	bmi	.LCB93
	b	.L6	@long jump
.LCB93:
	mvns	r2, r3
	mov	ip, r2
	movs	r6, #5
	add	ip, ip, r0
	mov	r4, ip
	movs	r5, #7
	strb	r6, [r3]
	adds	r3, r3, #1
	ands	r4, r5
	cmp	r0, r3
	bls	.L5
	cmp	r4, #0
	beq	.L7
	cmp	r4, #1
	beq	.L117
	cmp	r4, #2
	beq	.L118
	cmp	r4, #3
	beq	.L119
	cmp	r4, #4
	beq	.L120
	cmp	r4, #5
	beq	.L121
	cmp	r4, #6
	beq	.L122
	strb	r6, [r3]
	adds	r3, r3, #1
.L122:
	strb	r6, [r3]
	adds	r3, r3, #1
.L121:
	strb	r6, [r3]
	adds	r3, r3, #1
.L120:
	strb	r6, [r3]
	adds	r3, r3, #1
.L119:
	strb	r6, [r3]
	adds	r3, r3, #1
.L118:
	strb	r6, [r3]
	adds	r3, r3, #1
.L117:
	strb	r6, [r3]
	adds	r3, r3, #1
	cmp	r0, r3
	bls	.L5
.L7:
	strb	r6, [r3]
	strb	r6, [r3, #1]
	strb	r6, [r3, #2]
	strb	r6, [r3, #3]
	strb	r6, [r3, #4]
	strb	r6, [r3, #5]
	strb	r6, [r3, #6]
	strb	r6, [r3, #7]
	adds	r3, r3, #8
	cmp	r0, r3
	bhi	.L7
.L5:
	movs	r3, #1
	ands	r1, r3
.L2:
	cmp	r1, #0
	beq	.L1
	mvns	r2, r0
	mov	r8, r2
	adds	r1, r0, r1
	movs	r6, #0
	add	r8, r8, r1
	movs	r5, #7
	mov	r4, r8
	strb	r6, [r0]
	adds	r0, r0, #1
	ands	r5, r4
	cmp	r1, r0
	bls	.L1
	cmp	r5, #0
	beq	.L10
	cmp	r5, #1
	beq	.L111
	cmp	r5, #2
	beq	.L112
	cmp	r5, #3
	beq	.L113
	cmp	r5, #4
	beq	.L114
	cmp	r5, #5
	beq	.L115
	cmp	r5, #6
	beq	.L116
	strb	r6, [r0]
	adds	r0, r0, #1
.L116:
	strb	r6, [r0]
	adds	r0, r0, #1
.L115:
	strb	r6, [r0]
	adds	r0, r0, #1
.L114:
	strb	r6, [r0]
	adds	r0, r0, #1
.L113:
	strb	r6, [r0]
	adds	r0, r0, #1
.L112:
	strb	r6, [r0]
	adds	r0, r0, #1
.L111:
	strb	r6, [r0]
	adds	r0, r0, #1
	cmp	r1, r0
	bls	.L1
.L10:
	strb	r6, [r0]
	strb	r6, [r0, #1]
	strb	r6, [r0, #2]
	strb	r6, [r0, #3]
	strb	r6, [r0, #4]
	strb	r6, [r0, #5]
	strb	r6, [r0, #6]
	strb	r6, [r0, #7]
	adds	r0, r0, #8
	cmp	r1, r0
	bhi	.L10
.L1:
	@ sp needed
	pop	{r6}
	mov	r8, r6
	pop	{r4, r5, r6, pc}
.L6:
	mvns	r2, r3
	mov	r8, r2
	movs	r6, #10
	add	r8, r8, r0
	mov	r4, r8
	movs	r5, #7
	strb	r6, [r3]
	adds	r3, r3, #1
	ands	r4, r5
	cmp	r0, r3
	bls	.L5
	cmp	r4, #0
	beq	.L8
	cmp	r4, #1
	beq	.L123
	cmp	r4, #2
	beq	.L124
	cmp	r4, #3
	beq	.L125
	cmp	r4, #4
	beq	.L126
	cmp	r4, #5
	beq	.L127
	cmp	r4, #6
	beq	.L128
	strb	r6, [r3]
	adds	r3, r3, #1
.L128:
	strb	r6, [r3]
	adds	r3, r3, #1
.L127:
	strb	r6, [r3]
	adds	r3, r3, #1
.L126:
	strb	r6, [r3]
	adds	r3, r3, #1
.L125:
	strb	r6, [r3]
	adds	r3, r3, #1
.L124:
	strb	r6, [r3]
	adds	r3, r3, #1
.L123:
	strb	r6, [r3]
	adds	r3, r3, #1
	cmp	r0, r3
	bls	.L5
.L8:
	strb	r6, [r3]
	strb	r6, [r3, #1]
	strb	r6, [r3, #2]
	strb	r6, [r3, #3]
	strb	r6, [r3, #4]
	strb	r6, [r3, #5]
	strb	r6, [r3, #6]
	strb	r6, [r3, #7]
	adds	r3, r3, #8
	cmp	r0, r3
	bhi	.L8
	b	.L5
.L166:
	strb	r2, [r0]
	adds	r0, r0, #1
	b	.L134
	.size	paint, .-paint
	.ident	"GCC: (Gentoo 16.2.1_p20260926 p1) 16.2.1 20260926"
