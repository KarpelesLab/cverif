@ A routine in assembly that calls `copy` (see lib.c) with whatever its own caller left in
@ the registers: no call of the C sources, and nothing says what it passes.
	.syntax unified
	.thumb
	.text
	.global asm_entry
	.type asm_entry, %function
asm_entry:
	push {r4, lr}
	bl copy
	pop {r4, pc}
	.size asm_entry, .-asm_entry
