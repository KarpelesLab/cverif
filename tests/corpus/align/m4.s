@ Hand-written ARMv7E-M code for unaligned.c whose build attributes declare unaligned
@ accesses (Tag_CPU_unaligned_access): a misaligned LDR does not fault on such a core, a
@ misaligned LDRD or LDM does on every core.
	.syntax unified
	.cpu cortex-m4
	.eabi_attribute 34, 1
	.thumb
	.text

	.macro func name
	.align 1
	.global \name
	.type \name, %function
	.thumb_func
\name:
	.endm

	func packed_get
	ldr r0, [r0, #1]
	bx lr
	.size packed_get, .-packed_get

	func packed_set
	str r1, [r0, #1]
	bx lr
	.size packed_set, .-packed_set

	func packed_half
	ldrsh r0, [r0, #5]
	bx lr
	.size packed_half, .-packed_half

	func config_delay
	ldr r0, [r0, #8]
	bx lr
	.size config_delay, .-config_delay

	func config_sum
	ldrd r1, r2, [r0]
	adds r0, r1, r2
	bx lr
	.size config_sum, .-config_sum

	func buf_word
	ldm r0, {r0, r1}
	bx lr
	.size buf_word, .-buf_word

	func int_get
	ldr r0, [r0, #8]
	bx lr
	.size int_get, .-int_get

	func cast_get
	ldr r0, [r0]
	bx lr
	.size cast_get, .-cast_get

	func int_copy
	ldrd r2, r3, [r1]
	strd r2, r3, [r0]
	bx lr
	.size int_copy, .-int_copy

	func pa_get
	add r0, r0, r1, lsl #1
	ldrh r0, [r0, #1]
	bx lr
	.size pa_get, .-pa_get

	func pa_clear
	cbz r1, 2f
	adds r0, r0, #1
	movs r2, #0
1:	strh r2, [r0], #2
	subs r1, r1, #1
	bne 1b
2:	bx lr
	.size pa_clear, .-pa_clear

	func pa_last
	ldr r0, [r0, #17]
	bx lr
	.size pa_last, .-pa_last

	func cfg_delay
	ldr r0, [r0, #8]
	bx lr
	.size cfg_delay, .-cfg_delay
