/* The library's absolute values (Thumb-2), without source.
   BAD=1: abs returns its argument; BAD=2: abs branches on the sign.  (`other` is not a
   library function.) */
	.syntax unified
	.thumb
	.text
	.global abs
	.thumb_func
	.type abs, %function
abs:
#if BAD == 1
	bx	lr
#elif BAD == 2
	cmp	r0, #0
	bge	1f
	rsbs	r0, r0, #0
1:	bx	lr
#else
	cmp	r0, #0
	it	lt
	neglt	r0, r0
	bx	lr
#endif
	.size abs, . - abs
	.global labs
	.thumb_func
	.type labs, %function
labs:
	cmp	r0, #0
	it	lt
	neglt	r0, r0
	bx	lr
	.size labs, . - labs
	.global llabs
	.thumb_func
	.type llabs, %function
llabs:
	asrs	r2, r1, #31
	eors	r0, r0, r2
	eors	r1, r1, r2
	subs	r0, r0, r2
	sbc	r1, r1, r2
	bx	lr
	.size llabs, . - llabs
/* Another function that computes the same, which the source does not call. */
	.global other
	.thumb_func
	.type other, %function
other:
	cmp	r0, #0
	it	lt
	neglt	r0, r0
	bx	lr
	.size other, . - other
