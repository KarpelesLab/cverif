@ shade of shade-own.c as GCC 16.2.1 builds it (arm-none-eabi):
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
	.file	"shade-own.c"
	.text
	.align	1
	.p2align 2,,3
	.global	shade
	.syntax unified
	.code	16
	.thumb_func
	.type	shade, %function
shade:
	@ args = 0, pretend = 0, frame = 0
	@ frame_needed = 0, uses_anonymous_args = 0
	push	{r4, lr}
	cmp	r1, #0
	beq	.L1
	movs	r3, #3
	movs	r4, r3
	adds	r1, r0, r1
	ands	r4, r2
	tst	r3, r2
	beq	.L3
	cmp	r4, #1
	beq	.L4
	mvns	r2, r0
	mov	ip, r2
	movs	r3, #20
	add	ip, ip, r1
	movs	r2, #7
	mov	r4, ip
	strb	r3, [r0]
	adds	r0, r0, #1
	ands	r2, r4
	cmp	r1, r0
	bls	.L1
	cmp	r2, #0
	beq	.L8
	cmp	r2, #1
	beq	.L83
	cmp	r2, #2
	beq	.L84
	cmp	r2, #3
	beq	.L85
	cmp	r2, #4
	beq	.L86
	cmp	r2, #5
	beq	.L87
	cmp	r2, #6
	beq	.L88
	strb	r3, [r0]
	adds	r0, r0, #1
.L88:
	strb	r3, [r0]
	adds	r0, r0, #1
.L87:
	strb	r3, [r0]
	adds	r0, r0, #1
.L86:
	strb	r3, [r0]
	adds	r0, r0, #1
.L85:
	strb	r3, [r0]
	adds	r0, r0, #1
.L84:
	strb	r3, [r0]
	adds	r0, r0, #1
.L83:
	strb	r3, [r0]
	adds	r0, r0, #1
	cmp	r1, r0
	bls	.L1
.L8:
	strb	r3, [r0]
	strb	r3, [r0, #1]
	strb	r3, [r0, #2]
	strb	r3, [r0, #3]
	strb	r3, [r0, #4]
	strb	r3, [r0, #5]
	strb	r3, [r0, #6]
	strb	r3, [r0, #7]
	adds	r0, r0, #8
	cmp	r1, r0
	bhi	.L8
.L1:
	@ sp needed
	pop	{r4, pc}
.L3:
	mvns	r2, r0
	mov	ip, r2
	movs	r3, #5
	add	ip, ip, r1
	movs	r2, #7
	mov	r4, ip
	strb	r3, [r0]
	adds	r0, r0, #1
	ands	r2, r4
	cmp	r1, r0
	bls	.L1
	cmp	r2, #0
	beq	.L6
	cmp	r2, #1
	beq	.L95
	cmp	r2, #2
	beq	.L96
	cmp	r2, #3
	beq	.L97
	cmp	r2, #4
	beq	.L98
	cmp	r2, #5
	beq	.L99
	cmp	r2, #6
	beq	.L100
	strb	r3, [r0]
	adds	r0, r0, #1
.L100:
	strb	r3, [r0]
	adds	r0, r0, #1
.L99:
	strb	r3, [r0]
	adds	r0, r0, #1
.L98:
	strb	r3, [r0]
	adds	r0, r0, #1
.L97:
	strb	r3, [r0]
	adds	r0, r0, #1
.L96:
	strb	r3, [r0]
	adds	r0, r0, #1
.L95:
	strb	r3, [r0]
	adds	r0, r0, #1
	cmp	r1, r0
	bls	.L1
.L6:
	strb	r3, [r0]
	strb	r3, [r0, #1]
	strb	r3, [r0, #2]
	strb	r3, [r0, #3]
	strb	r3, [r0, #4]
	strb	r3, [r0, #5]
	strb	r3, [r0, #6]
	strb	r3, [r0, #7]
	adds	r0, r0, #8
	cmp	r1, r0
	bhi	.L6
	b	.L1
.L4:
	mvns	r2, r0
	mov	ip, r2
	movs	r3, #10
	add	ip, ip, r1
	movs	r2, #7
	mov	r4, ip
	strb	r3, [r0]
	adds	r0, r0, #1
	ands	r2, r4
	cmp	r1, r0
	bls	.L1
	cmp	r2, #0
	beq	.L7
	cmp	r2, #1
	beq	.L89
	cmp	r2, #2
	beq	.L90
	cmp	r2, #3
	beq	.L91
	cmp	r2, #4
	beq	.L92
	cmp	r2, #5
	beq	.L93
	cmp	r2, #6
	beq	.L94
	strb	r3, [r0]
	adds	r0, r0, #1
.L94:
	strb	r3, [r0]
	adds	r0, r0, #1
.L93:
	strb	r3, [r0]
	adds	r0, r0, #1
.L92:
	strb	r3, [r0]
	adds	r0, r0, #1
.L91:
	strb	r3, [r0]
	adds	r0, r0, #1
.L90:
	strb	r3, [r0]
	adds	r0, r0, #1
.L89:
	strb	r3, [r0]
	adds	r0, r0, #1
	cmp	r1, r0
	bls	.L1
.L7:
	strb	r3, [r0]
	strb	r3, [r0, #1]
	strb	r3, [r0, #2]
	strb	r3, [r0, #3]
	strb	r3, [r0, #4]
	strb	r3, [r0, #5]
	strb	r3, [r0, #6]
	strb	r3, [r0, #7]
	adds	r0, r0, #8
	cmp	r1, r0
	bhi	.L7
	b	.L1
	.size	shade, .-shade
	.ident	"GCC: (Gentoo 16.2.1_p20260926 p1) 16.2.1 20260926"
