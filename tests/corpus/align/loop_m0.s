@ Hand-written ARMv6-M code for loop.c: the same word loads of the structure's members in
@ both loops, at every iteration.
	.syntax unified
	.cpu cortex-m0
	.thumb
	.text

	.macro func name
	.align 1
	.global \name
	.type \name, %function
	.thumb_func
\name:
	.endm

	.macro body
	push {r4, r5, r6, lr}
	movs r5, r0
	movs r4, r1
	movs r6, #0
1:	ldrb r1, [r4]
	cmp r1, #0
	beq 2f
	ldr r3, [r5, #4]
	ldr r0, [r5, #0]
	blx r3
	adds r4, r4, #1
	adds r6, r6, #1
	b 1b
2:	movs r0, r6
	pop {r4, r5, r6, pc}
	.endm

	func out_each
	body
	.size out_each, .-out_each

	func pout_each
	body
	.size pout_each, .-pout_each
