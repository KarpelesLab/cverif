@ blit of blit.c as GCC 16.2.1 builds it (arm-none-eabi):
@ arm-none-eabi-gcc -mcpu=cortex-m0 -mthumb -ffreestanding -O2 -funroll-loops -S
@ (each loop unrolled eight times, its remainder run first; see tests/unrolled_shapes.rs)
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
	.file	"blit.c"
	.text
	.align	1
	.p2align 2,,3
	.global	blit
	.syntax unified
	.code	16
	.thumb_func
	.type	blit, %function
blit:
	@ args = 0, pretend = 0, frame = 0
	@ frame_needed = 0, uses_anonymous_args = 0
	push	{r4, lr}
	cmp	r2, #0
	beq	.L1
	adds	r2, r0, r2
	lsls	r3, r3, #31
	bpl	.L3
	mvns	r3, r0
	mov	ip, r3
	add	ip, ip, r2
	mov	r4, ip
	movs	r3, #7
	ands	r3, r4
	ldrb	r4, [r1]
	adds	r1, r1, #1
	strb	r4, [r0]
	adds	r0, r0, #1
	cmp	r2, r0
	bls	.L1
	cmp	r3, #0
	beq	.L4
	cmp	r3, #1
	beq	.L56
	cmp	r3, #2
	beq	.L57
	cmp	r3, #3
	beq	.L58
	cmp	r3, #4
	beq	.L59
	cmp	r3, #5
	beq	.L60
	cmp	r3, #6
	beq	.LCB37
	b	.L84	@long jump
.LCB37:
.L61:
	ldrb	r4, [r1]
	adds	r1, r1, #1
	strb	r4, [r0]
	adds	r0, r0, #1
.L60:
	ldrb	r3, [r1]
	adds	r1, r1, #1
	strb	r3, [r0]
	adds	r0, r0, #1
.L59:
	ldrb	r4, [r1]
	adds	r1, r1, #1
	strb	r4, [r0]
	adds	r0, r0, #1
.L58:
	ldrb	r3, [r1]
	adds	r1, r1, #1
	strb	r3, [r0]
	adds	r0, r0, #1
.L57:
	ldrb	r4, [r1]
	adds	r1, r1, #1
	strb	r4, [r0]
	adds	r0, r0, #1
.L56:
	ldrb	r3, [r1]
	adds	r1, r1, #1
	strb	r3, [r0]
	adds	r0, r0, #1
	cmp	r2, r0
	bls	.L1
.L4:
	ldrb	r4, [r1]
	strb	r4, [r0]
	ldrb	r3, [r1, #1]
	strb	r3, [r0, #1]
	ldrb	r4, [r1, #2]
	strb	r4, [r0, #2]
	ldrb	r3, [r1, #3]
	strb	r3, [r0, #3]
	ldrb	r4, [r1, #4]
	strb	r4, [r0, #4]
	ldrb	r3, [r1, #5]
	strb	r3, [r0, #5]
	ldrb	r4, [r1, #6]
	strb	r4, [r0, #6]
	ldrb	r3, [r1, #7]
	adds	r1, r1, #8
	strb	r3, [r0, #7]
	adds	r0, r0, #8
	cmp	r2, r0
	bhi	.L4
.L1:
	@ sp needed
	pop	{r4, pc}
.L3:
	mvns	r3, r0
	mov	ip, r3
	add	ip, ip, r2
	mov	r4, ip
	movs	r3, #7
	ands	r3, r4
	ldrb	r4, [r1]
	adds	r1, r1, #1
	mvns	r4, r4
	strb	r4, [r0]
	adds	r0, r0, #1
	cmp	r2, r0
	bls	.L1
	cmp	r3, #0
	beq	.L5
	cmp	r3, #1
	beq	.L62
	cmp	r3, #2
	beq	.L63
	cmp	r3, #3
	beq	.L64
	cmp	r3, #4
	beq	.L65
	cmp	r3, #5
	beq	.L66
	cmp	r3, #6
	bne	.L85
.L67:
	ldrb	r3, [r1]
	adds	r1, r1, #1
	mvns	r4, r3
	strb	r4, [r0]
	adds	r0, r0, #1
.L66:
	ldrb	r3, [r1]
	adds	r1, r1, #1
	mvns	r4, r3
	strb	r4, [r0]
	adds	r0, r0, #1
.L65:
	ldrb	r3, [r1]
	adds	r1, r1, #1
	mvns	r4, r3
	strb	r4, [r0]
	adds	r0, r0, #1
.L64:
	ldrb	r3, [r1]
	adds	r1, r1, #1
	mvns	r4, r3
	strb	r4, [r0]
	adds	r0, r0, #1
.L63:
	ldrb	r3, [r1]
	adds	r1, r1, #1
	mvns	r4, r3
	strb	r4, [r0]
	adds	r0, r0, #1
.L62:
	ldrb	r3, [r1]
	adds	r1, r1, #1
	mvns	r4, r3
	strb	r4, [r0]
	adds	r0, r0, #1
	cmp	r2, r0
	bls	.L1
.L5:
	ldrb	r3, [r1]
	mvns	r4, r3
	strb	r4, [r0]
	ldrb	r3, [r1, #1]
	mvns	r4, r3
	strb	r4, [r0, #1]
	ldrb	r3, [r1, #2]
	mvns	r4, r3
	strb	r4, [r0, #2]
	ldrb	r3, [r1, #3]
	mvns	r4, r3
	strb	r4, [r0, #3]
	ldrb	r3, [r1, #4]
	mvns	r4, r3
	strb	r4, [r0, #4]
	ldrb	r3, [r1, #5]
	mvns	r4, r3
	strb	r4, [r0, #5]
	ldrb	r3, [r1, #6]
	mvns	r4, r3
	strb	r4, [r0, #6]
	ldrb	r3, [r1, #7]
	adds	r1, r1, #8
	mvns	r4, r3
	strb	r4, [r0, #7]
	adds	r0, r0, #8
	cmp	r2, r0
	bhi	.L5
	b	.L1
.L85:
	ldrb	r3, [r1]
	adds	r1, r1, #1
	mvns	r4, r3
	strb	r4, [r0]
	adds	r0, r0, #1
	b	.L67
.L84:
	ldrb	r3, [r1]
	adds	r1, r1, #1
	strb	r3, [r0]
	adds	r0, r0, #1
	b	.L61
	.size	blit, .-blit
	.ident	"GCC: (Gentoo 16.2.1_p20260926 p1) 16.2.1 20260926"
