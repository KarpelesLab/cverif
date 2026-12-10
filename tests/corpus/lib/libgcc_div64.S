/* libgcc's ARMv7-M `__aeabi_uldivmod` and `__aeabi_ldivmod` (GCC 16, `bpabi.S`), as the
 * installed toolchain's libgcc has them, calling libgcc's own `__udivmoddi4` (linked from the
 * toolchain), with one mistake each (#135):
 * MUTANT 1: `__aeabi_uldivmod` returns the remainder plus one;
 * MUTANT 2: `__aeabi_ldivmod` leaves the remainder positive for a negative dividend and a
 *           positive divisor;
 * MUTANT 3: `__aeabi_uldivmod` stores the remainder at 0x20000000, outside its frame.
 * (Without a mutant this file is not linked: the tests take libgcc's routines as they are.) */
#ifndef MUTANT
#define MUTANT 0
#endif
	.syntax unified
	.thumb
	.text

	.global __aeabi_uldivmod
	.type __aeabi_uldivmod, %function
	.thumb_func
__aeabi_uldivmod:
	cbnz	r3, 1f
	cbnz	r2, 1f
	movs	r0, #0
	movs	r1, #0
	bx	lr
1:	sub.w	ip, sp, #8
	strd	ip, lr, [sp, #-16]!
	bl	__udivmoddi4
	ldr.w	lr, [sp, #4]
	ldrd	r2, r3, [sp, #8]
	add	sp, #16
#if MUTANT == 1
	adds	r2, r2, #1
	adc	r3, r3, #0
#endif
#if MUTANT == 3
	mov.w	ip, #0x20000000
	strd	r2, r3, [ip]
#endif
	bx	lr

	.global __aeabi_ldivmod
	.type __aeabi_ldivmod, %function
	.thumb_func
__aeabi_ldivmod:
	cbnz	r3, 1f
	cbnz	r2, 1f
	movs	r0, #0
	movs	r1, #0
	bx	lr
1:	sub.w	ip, sp, #8
	strd	ip, lr, [sp, #-16]!
	cmp	r1, #0
	blt.n	2f
	cmp	r3, #0
	blt.n	4f
	bl	__udivmoddi4
	ldr.w	lr, [sp, #4]
	ldrd	r2, r3, [sp, #8]
	add	sp, #16
	bx	lr
2:	negs	r0, r0
	sbc.w	r1, r1, r1, lsl #1
	cmp	r3, #0
	blt.n	3f
	bl	__udivmoddi4
	ldr.w	lr, [sp, #4]
	ldrd	r2, r3, [sp, #8]
	add	sp, #16
	negs	r0, r0
	sbc.w	r1, r1, r1, lsl #1
#if MUTANT != 2
	negs	r2, r2
	sbc.w	r3, r3, r3, lsl #1
#endif
	bx	lr
3:	negs	r2, r2
	sbc.w	r3, r3, r3, lsl #1
	bl	__udivmoddi4
	ldr.w	lr, [sp, #4]
	ldrd	r2, r3, [sp, #8]
	add	sp, #16
	negs	r2, r2
	sbc.w	r3, r3, r3, lsl #1
	bx	lr
4:	negs	r2, r2
	sbc.w	r3, r3, r3, lsl #1
	bl	__udivmoddi4
	ldr.w	lr, [sp, #4]
	ldrd	r2, r3, [sp, #8]
	add	sp, #16
	negs	r0, r0
	sbc.w	r1, r1, r1, lsl #1
	bx	lr
