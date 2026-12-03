/* Run-time routines that do not do what their names say (linked before the real ones).
   BAD=1: __aeabi_llsl loses the high word; BAD=2: __aeabi_uidiv returns the dividend. */
	.syntax unified
	.thumb
	.text
#if BAD == 1
	.global __aeabi_llsl
	.thumb_func
	.type __aeabi_llsl, %function
__aeabi_llsl:
	lsls	r0, r0, r2
	movs	r1, #0
	bx	lr
	.size __aeabi_llsl, . - __aeabi_llsl
#endif
#if BAD == 2
	.global __aeabi_uidiv
	.thumb_func
	.type __aeabi_uidiv, %function
__aeabi_uidiv:
	bx	lr
	.size __aeabi_uidiv, . - __aeabi_uidiv
#endif
