@ Hand-written ARMv6-M code for ub_order.c that does what the source does up to each point
@ where the program may stop: proved.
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

	func after_call
	push {r4, lr}
	movs r4, r0
	bl stop
	ldr r0, [r4]
	pop {r4, pc}
	.size after_call, .-after_call

	func index_after_call
	push {r4, lr}
	movs r4, r0
	bl note
	ldr r3, =arr
	lsls r4, r4, #2
	movs r2, #1
	str r2, [r3, r4]
	pop {r4, pc}
	.pool
	.size index_after_call, .-index_after_call

	func store_after_volatile
	movs r3, #1
	str r3, [r0]
	str r2, [r1]
	bx lr
	.size store_after_volatile, .-store_after_volatile

	func volatile_then_index
	movs r3, #1
	str r3, [r0]
	ldr r3, =arr
	lsls r1, r1, #2
	movs r2, #2
	str r2, [r3, r1]
	bx lr
	.pool
	.size volatile_then_index, .-volatile_then_index

	func stop_then_unreachable
	push {r4, lr}
	bl stop
	pop {r4, pc}
	.size stop_then_unreachable, .-stop_then_unreachable

	func read_then_past_end
	ldr r1, [r0]
	ldr r3, =arr
	ldr r0, [r3, #16]
	adds r0, r0, r1
	bx lr
	.pool
	.size read_then_past_end, .-read_then_past_end

	func overflow_after_call
	push {r4, lr}
	movs r4, r0
	bl note
	adds r4, r4, #1
	ldr r3, =g
	str r4, [r3]
	pop {r4, pc}
	.pool
	.size overflow_after_call, .-overflow_after_call

	func deref_after_call
	push {r4, lr}
	movs r4, r0
	movs r0, #0
	bl note
	movs r3, #1
	str r3, [r4]
	pop {r4, pc}
	.size deref_after_call, .-deref_after_call

	func notes_then_store
	push {r4, r5, r6, lr}
	movs r5, r0
	movs r6, r1
	movs r4, #0
1:	cmp r4, r5
	bge 2f
	movs r0, r4
	bl note
	adds r4, r4, #1
	b 1b
2:	movs r3, #0
	str r3, [r6]
	pop {r4, r5, r6, pc}
	.size notes_then_store, .-notes_then_store

	.bss
	.align 2
	.global arr
	.type arr, %object
arr:
	.space 16
	.size arr, 16

	.global g
	.type g, %object
g:
	.space 4
	.size g, 4
