@ Hand-written ARMv6-M code for pure.c: the load, which faults on a misaligned address, made
@ before the call that may stop, with strlen (whose result the source does not use) left out.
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
	ldr r1, [r4]
	bl stop
	ldr r0, [r4]
	pop {r4, pc}
	.size stop_then_strlen, .-stop_then_strlen
