/* cases.c's switches as a Thumb-1 compiler dispatches them: the value in r0 (r3 for
   __ARM_common_switch8), a call of the dispatcher and the table after the call.  The signed
   tables go back to a case placed before the call. */
	.syntax unified
	.thumb
	.text

	.global sq
	.type sq, %function
	.thumb_func
sq:	push	{r4, lr}
	b	2f
1:	movs	r0, #20
	pop	{r4, pc}
2:	cmp	r0, #2
	bhi	3f
	bl	__gnu_thumb1_case_sqi
.Lsq:	.byte	(4f - .Lsq) / 2
	.byte	(1b - .Lsq) / 2
	.byte	(5f - .Lsq) / 2
	.p2align 1
4:	movs	r0, #10
	pop	{r4, pc}
5:	movs	r0, #30
	pop	{r4, pc}
3:	movs	r0, #1
	negs	r0, r0
	pop	{r4, pc}
	.size sq, . - sq

	.global uq
	.type uq, %function
	.thumb_func
uq:	push	{r4, lr}
	cmp	r0, #2
	bhi	3f
	bl	__gnu_thumb1_case_uqi
.Luq:	.byte	(4f - .Luq) / 2
	.byte	(1f - .Luq) / 2
	.byte	(5f - .Luq) / 2
	.p2align 1
4:	movs	r0, #11
	pop	{r4, pc}
1:	movs	r0, #21
	pop	{r4, pc}
5:	movs	r0, #31
	pop	{r4, pc}
3:	movs	r0, #1
	negs	r0, r0
	pop	{r4, pc}
	.size uq, . - uq

	.global sh
	.type sh, %function
	.thumb_func
sh:	push	{r4, lr}
	b	2f
1:	movs	r0, #22
	pop	{r4, pc}
2:	cmp	r0, #2
	bhi	3f
	bl	__gnu_thumb1_case_shi
.Lsh:	.2byte	(4f - .Lsh) / 2
	.2byte	(1b - .Lsh) / 2
	.2byte	(5f - .Lsh) / 2
4:	movs	r0, #12
	pop	{r4, pc}
5:	movs	r0, #32
	pop	{r4, pc}
3:	movs	r0, #1
	negs	r0, r0
	pop	{r4, pc}
	.size sh, . - sh

	.global uh
	.type uh, %function
	.thumb_func
uh:	push	{r4, lr}
	cmp	r0, #2
	bhi	3f
	bl	__gnu_thumb1_case_uhi
.Luh:	.2byte	(4f - .Luh) / 2
	.2byte	(1f - .Luh) / 2
	.2byte	(5f - .Luh) / 2
4:	movs	r0, #13
	pop	{r4, pc}
1:	movs	r0, #23
	pop	{r4, pc}
5:	movs	r0, #33
	pop	{r4, pc}
3:	movs	r0, #1
	negs	r0, r0
	pop	{r4, pc}
	.size uh, . - uh

	.global sw
	.type sw, %function
	.thumb_func
sw:	push	{r4, lr}
	b	2f
1:	movs	r0, #24
	pop	{r4, pc}
2:	cmp	r0, #2
	bhi	3f
	bl	__gnu_thumb1_case_si
	.p2align 2
.Lsw:	.4byte	4f - .Lsw
	.4byte	1b - .Lsw
	.4byte	5f - .Lsw
4:	movs	r0, #14
	pop	{r4, pc}
5:	movs	r0, #34
	pop	{r4, pc}
3:	movs	r0, #1
	negs	r0, r0
	pop	{r4, pc}
	.size sw, . - sw

/* __ARM_common_switch8: the number of cases N at t = LR & ~1 (here, LR - 1), the N entries
   and the default entry after it, and the dispatcher goes to t + 1 + 2 * entry. */
	.global ac
	.type ac, %function
	.thumb_func
ac:	push	{r4, lr}
	movs	r3, r0
	bl	__ARM_common_switch8
.Lac:	.byte	3
	.byte	(4f - .Lac) / 2
	.byte	(1f - .Lac) / 2
	.byte	(5f - .Lac) / 2
	.byte	(3f - .Lac) / 2
	.p2align 1
4:	movs	r0, #15
	pop	{r4, pc}
1:	movs	r0, #25
	pop	{r4, pc}
5:	movs	r0, #35
	pop	{r4, pc}
3:	movs	r0, #1
	negs	r0, r0
	pop	{r4, pc}
	.size ac, . - ac
