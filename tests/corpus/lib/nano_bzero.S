/* newlib-nano's `explicit_bzero` and `bzero` for ARMv7E-M (#180: the Trezor Model T kernel
 * 2.13.1): `explicit_bzero` is a jump to `bzero`, which moves the length to where `memset`
 * takes it, clears the fill value and jumps to `memset` (here the wrapper of rust_thunks.S
 * around compiler_builtins' routine). */
	.syntax unified
	.cpu cortex-m4
	.thumb
	.text

	.global explicit_bzero
	.type explicit_bzero, %function
	.thumb_func
explicit_bzero:
	b.w	bzero
	.size explicit_bzero, .-explicit_bzero

	.global bzero
	.type bzero, %function
	.thumb_func
bzero:
	mov	r2, r1
	movs	r1, #0
	b.w	memset
	.size bzero, .-bzero
