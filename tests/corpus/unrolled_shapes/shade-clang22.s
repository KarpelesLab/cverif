@ shade of shade.c as clang 22.1.8 builds it:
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
	.file	"shade.c"
	.text
	.globl	shade                           @ -- Begin function shade
	.p2align	1
	.type	shade,%function
	.code	16
	.thumb_func
shade:                                  @ @shade
@ %bb.0:
	cmp	r1, #0
	beq	.LBB0_18
@ %bb.1:
	adds	r1, r0, r1
	movs	r3, #3
	ands	r2, r3
	beq	.LBB0_8
@ %bb.2:
	cmp	r2, #1
	bne	.LBB0_13
@ %bb.3:
	movs	r2, #10
.LBB0_4:                                @ =>This Inner Loop Header: Depth=1
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r0, r1
	bhs	.LBB0_18
@ %bb.5:                                @   in Loop: Header=BB0_4 Depth=1
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r0, r1
	bhs	.LBB0_18
@ %bb.6:                                @   in Loop: Header=BB0_4 Depth=1
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r0, r1
	bhs	.LBB0_18
@ %bb.7:                                @   in Loop: Header=BB0_4 Depth=1
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r0, r1
	blo	.LBB0_4
	b	.LBB0_18
.LBB0_8:
	movs	r2, #5
.LBB0_9:                                @ =>This Inner Loop Header: Depth=1
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r0, r1
	bhs	.LBB0_18
@ %bb.10:                               @   in Loop: Header=BB0_9 Depth=1
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r0, r1
	bhs	.LBB0_18
@ %bb.11:                               @   in Loop: Header=BB0_9 Depth=1
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r0, r1
	bhs	.LBB0_18
@ %bb.12:                               @   in Loop: Header=BB0_9 Depth=1
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r0, r1
	blo	.LBB0_9
	b	.LBB0_18
.LBB0_13:
	movs	r2, #20
.LBB0_14:                               @ =>This Inner Loop Header: Depth=1
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r0, r1
	bhs	.LBB0_18
@ %bb.15:                               @   in Loop: Header=BB0_14 Depth=1
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r0, r1
	bhs	.LBB0_18
@ %bb.16:                               @   in Loop: Header=BB0_14 Depth=1
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r0, r1
	bhs	.LBB0_18
@ %bb.17:                               @   in Loop: Header=BB0_14 Depth=1
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r0, r1
	blo	.LBB0_14
.LBB0_18:
	bx	lr
.Lfunc_end0:
	.size	shade, .Lfunc_end0-shade
                                        @ -- End function
	.ident	"clang version 22.1.8"
	.section	".note.GNU-stack","",%progbits
	.eabi_attribute	30, 1	@ Tag_ABI_optimization_goals
