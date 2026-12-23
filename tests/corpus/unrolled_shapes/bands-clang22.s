@ bands of bands.c as clang 22.1.8 builds it:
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
	.file	"bands.c"
	.text
	.globl	bands                           @ -- Begin function bands
	.p2align	1
	.type	bands,%function
	.code	16
	.thumb_func
bands:                                  @ @bands
@ %bb.0:
	push	{r4, lr}
	cmp	r1, #0
	beq	.LBB0_7
@ %bb.1:
	adds	r1, r0, r1
	movs	r3, #5
.LBB0_2:                                @ =>This Inner Loop Header: Depth=1
	strb	r3, [r0]
	adds	r4, r0, #1
	cmp	r4, r1
	bhs	.LBB0_6
@ %bb.3:                                @   in Loop: Header=BB0_2 Depth=1
	strb	r3, [r0, #1]
	adds	r4, r0, #2
	cmp	r4, r1
	bhs	.LBB0_6
@ %bb.4:                                @   in Loop: Header=BB0_2 Depth=1
	strb	r3, [r0, #2]
	adds	r4, r0, #3
	cmp	r4, r1
	bhs	.LBB0_6
@ %bb.5:                                @   in Loop: Header=BB0_2 Depth=1
	strb	r3, [r0, #3]
	adds	r0, r0, #4
	cmp	r0, r1
	blo	.LBB0_2
	b	.LBB0_7
.LBB0_6:
	mov	r0, r4
.LBB0_7:
	cmp	r2, #0
	beq	.LBB0_13
@ %bb.8:
	adds	r1, r0, r2
	movs	r2, #10
.LBB0_9:                                @ =>This Inner Loop Header: Depth=1
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r0, r1
	bhs	.LBB0_13
@ %bb.10:                               @   in Loop: Header=BB0_9 Depth=1
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r0, r1
	bhs	.LBB0_13
@ %bb.11:                               @   in Loop: Header=BB0_9 Depth=1
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r0, r1
	bhs	.LBB0_13
@ %bb.12:                               @   in Loop: Header=BB0_9 Depth=1
	strb	r2, [r0]
	adds	r0, r0, #1
	cmp	r0, r1
	blo	.LBB0_9
.LBB0_13:
	pop	{r4, pc}
.Lfunc_end0:
	.size	bands, .Lfunc_end0-bands
                                        @ -- End function
	.ident	"clang version 22.1.8"
	.section	".note.GNU-stack","",%progbits
	.eabi_attribute	30, 1	@ Tag_ABI_optimization_goals
