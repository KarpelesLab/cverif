@ A routine in assembly that calls another function of the program.  The function of lib.c
@ is not named here, in a comment either: any word of an assembly file that is its name
@ counts as a use of it.
	.syntax unified
	.thumb
	.text
	.global asm_entry
	.type asm_entry, %function
asm_entry:
	push {r4, lr}
	bl memcpy
	pop {r4, pc}
	.size asm_entry, .-asm_entry
