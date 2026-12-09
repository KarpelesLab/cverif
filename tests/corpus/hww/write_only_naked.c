/* The other unit of write_only.c's NAKED_ELSEWHERE (issue #128): the `naked` function that
   unit declares and calls. */
__attribute__((naked)) void stack_switch(void) { __asm__ volatile("bx lr"); }
