@ blit of blit.c as clang 22.1.8 builds it:
@ clang --target=arm-none-eabi -mcpu=cortex-m0 -mthumb -ffreestanding -O2 -funroll-loops -S
@ (each loop unrolled four times with a test after each copy; see tests/unrolled_shapes.rs)
	.syntax	unified
	.eabi_attribute	67, "2.09"	@ Tag_conformance
	.cpu	cortex-m0
	.eabi_attribute	6, 12	@ Tag_CPU_arch
	.eabi_attribute	7, 77	@ Tag_CPU_arch_profile
	.eabi_attribute	8, 0	@ Tag_ARM_ISA_use
	.eabi_attribute	9, 1	@ Tag_THUMB_ISA_use
	.eabi_attribute	34, 0	@ Tag_CPU_unaligned_access
	.eabi_attribute	17, 1	@ Tag_ABI_PCS_GOT_use
	.eabi_attribute	20, 1	@ Tag_ABI_FP_denormal
	.eabi_attribute	21, 0	@ Tag_ABI_FP_exceptions
	.eabi_attribute	23, 3	@ Tag_ABI_FP_number_model
	.eabi_attribute	24, 1	@ Tag_ABI_align_needed
	.eabi_attribute	25, 1	@ Tag_ABI_align_preserved
	.eabi_attribute	38, 1	@ Tag_ABI_FP_16bit_format
	.eabi_attribute	18, 4	@ Tag_ABI_PCS_wchar_t
	.eabi_attribute	26, 2	@ Tag_ABI_enum_size
	.eabi_attribute	14, 0	@ Tag_ABI_PCS_R9_use
	.file	"blit.c"
	.text
	.globl	blit                            @ -- Begin function blit
	.p2align	1
	.type	blit,%function
	.code	16
	.thumb_func
blit:                                   @ @blit
@ %bb.0:
	cmp	r2, #0
	beq	.LBB0_10
@ %bb.1:
	adds	r2, r0, r2
	lsls	r3, r3, #31
	bne	.LBB0_6
.LBB0_2:                                @ =>This Inner Loop Header: Depth=1
	ldrb	r3, [r1]
	mvns	r3, r3
	strb	r3, [r0]
	adds	r0, r0, #1
	cmp	r0, r2
	bhs	.LBB0_10
@ %bb.3:                                @   in Loop: Header=BB0_2 Depth=1
	ldrb	r3, [r1, #1]
	mvns	r3, r3
	strb	r3, [r0]
	adds	r0, r0, #1
	cmp	r0, r2
	bhs	.LBB0_10
@ %bb.4:                                @   in Loop: Header=BB0_2 Depth=1
	ldrb	r3, [r1, #2]
	mvns	r3, r3
	strb	r3, [r0]
	adds	r0, r0, #1
	cmp	r0, r2
	bhs	.LBB0_10
@ %bb.5:                                @   in Loop: Header=BB0_2 Depth=1
	ldrb	r3, [r1, #3]
	mvns	r3, r3
	strb	r3, [r0]
	adds	r1, r1, #4
	adds	r0, r0, #1
	cmp	r0, r2
	blo	.LBB0_2
	b	.LBB0_10
.LBB0_6:                                @ =>This Inner Loop Header: Depth=1
	ldrb	r3, [r1]
	strb	r3, [r0]
	adds	r0, r0, #1
	cmp	r0, r2
	bhs	.LBB0_10
@ %bb.7:                                @   in Loop: Header=BB0_6 Depth=1
	ldrb	r3, [r1, #1]
	strb	r3, [r0]
	adds	r0, r0, #1
	cmp	r0, r2
	bhs	.LBB0_10
@ %bb.8:                                @   in Loop: Header=BB0_6 Depth=1
	ldrb	r3, [r1, #2]
	strb	r3, [r0]
	adds	r0, r0, #1
	cmp	r0, r2
	bhs	.LBB0_10
@ %bb.9:                                @   in Loop: Header=BB0_6 Depth=1
	ldrb	r3, [r1, #3]
	strb	r3, [r0]
	adds	r1, r1, #4
	adds	r0, r0, #1
	cmp	r0, r2
	blo	.LBB0_6
.LBB0_10:
	bx	lr
.Lfunc_end0:
	.size	blit, .Lfunc_end0-blit
                                        @ -- End function
	.ident	"clang version 22.1.8"
	.section	".note.GNU-stack","",%progbits
	.eabi_attribute	30, 1	@ Tag_ABI_optimization_goals
