/* compiler_builtins' C names are weak functions that tail-jump to the mangled routines;
 * newlib's explicit_bzero jumps to bzero, which jumps to memset. */
	.syntax unified
	.thumb
	.text

	.weak memcpy
	.type memcpy, %function
	.thumb_func
memcpy:
	b _RNvCs5QaQ_17compiler_builtins3mem6memcpy
	.size memcpy, .-memcpy

	.weak memset
	.type memset, %function
	.thumb_func
memset:
#if MUTANT == 3
	b _RNvCs5QaQ_17compiler_builtins3mem6memcpy
#else
	b _RNvCs5QaQ_17compiler_builtins3mem6memset
#endif
	.size memset, .-memset

	.global explicit_bzero
	.type explicit_bzero, %function
	.thumb_func
explicit_bzero:
	b bzero
	.size explicit_bzero, .-explicit_bzero

	.global bzero
	.type bzero, %function
	.thumb_func
bzero:
	mov r2, r1
	movs r1, #0
	b memset
	.size bzero, .-bzero

/* The run-time ABI's names, as compiler_builtins gives them. */
	.weak __aeabi_memcpy
	.type __aeabi_memcpy, %function
	.thumb_func
__aeabi_memcpy:
	b _RNvCs5QaQ_17compiler_builtins3mem6memcpy
	.size __aeabi_memcpy, .-__aeabi_memcpy

	.weak __aeabi_memclr
	.type __aeabi_memclr, %function
	.weak __aeabi_memclr4
	.type __aeabi_memclr4, %function
	.thumb_func
__aeabi_memclr:
__aeabi_memclr4:
	mov r2, r1
	movs r1, #0
	b _RNvCs5QaQ_17compiler_builtins3mem6memset
	.size __aeabi_memclr, .-__aeabi_memclr
	.size __aeabi_memclr4, .-__aeabi_memclr4
