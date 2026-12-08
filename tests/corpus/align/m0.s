@ Hand-written ARMv6-M code for unaligned.c: word and halfword accesses where the source
@ promises no alignment (each faults on the core where the address is not a multiple of the
@ access size), and the same accesses where it does.
	.syntax unified
	.cpu CPU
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
	adds r0, r0, #1
	ldr r0, [r0]
	bx lr
	.size packed_get, .-packed_get

	func packed_set
	adds r0, r0, #1
	str r1, [r0]
	bx lr
	.size packed_set, .-packed_set

	func packed_half
	movs r1, #5
	ldrsh r0, [r0, r1]
	bx lr
	.size packed_half, .-packed_half

	func config_delay
	ldr r0, [r0, #8]
	bx lr
	.size config_delay, .-config_delay

	func config_sum
	ldmia r0!, {r1, r2}
	adds r0, r1, r2
	bx lr
	.size config_sum, .-config_sum

	func buf_word
	ldr r0, [r0]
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
	ldmia r1!, {r2, r3}
	stmia r0!, {r2, r3}
	bx lr
	.size int_copy, .-int_copy

	func pa_get
	lsls r1, r1, #1
	adds r0, r0, r1
	adds r0, r0, #1
	ldrh r0, [r0]
	bx lr
	.size pa_get, .-pa_get

@ A loop: the source's element accesses promise nothing at any iteration.
	func pa_clear
	cmp r1, #0
	beq 2f
	adds r0, r0, #1
	movs r2, #0
1:	strh r2, [r0]
	adds r0, r0, #2
	subs r1, r1, #1
	bne 1b
2:	bx lr
	.size pa_clear, .-pa_clear

	func pa_last
	adds r0, r0, #17
	ldr r0, [r0]
	bx lr
	.size pa_last, .-pa_last

	func cfg_delay
	ldr r0, [r0, #8]
	bx lr
	.size cfg_delay, .-cfg_delay
