@ Hand-written ARMv6-M code for pure.c: strlen (whose result the source does not use) left
@ out, the load after the call that may stop; and the load where the source calls strlen.
	.syntax unified
	.cpu cortex-m0
	.thumb
	.text

	.align 1
	.global stop_then_strlen
	.type stop_then_strlen, %function
	.thumb_func
stop_then_strlen:
	push {r4, lr}
	movs r4, r0
	bl stop
	ldr r0, [r4]
	pop {r4, pc}
	.size stop_then_strlen, .-stop_then_strlen

	.align 1
	.global strlen_then_load
	.type strlen_then_load, %function
	.thumb_func
strlen_then_load:
	ldr r0, [r0]
	bx lr
	.size strlen_then_load, .-strlen_then_load
