/* Functions the linker has to reach through stubs: `.far` is 32 MB from `.text`. */
#ifndef MUTANT
#define MUTANT 0
#endif
__attribute__((section(".far"), noinline)) int far_add(int a, int b) { return a + b + 1; }
__attribute__((section(".far"), noinline)) int far_twice(int a) { return far_add(a, a); }
__attribute__((noinline)) int near_mul(int a) { return a * 3; }
#ifdef BUILD
/* (The build may differ from the source the verifier reads: MUTANT 1 calls another function
   through its stub.) */
#if MUTANT == 1
int use(int a) { return far_twice(a) + near_mul(a); }
#else
int use(int a) { return far_add(a, 2) + near_mul(a); }
#endif
#else
int use(int a) { return far_add(a, 2) + near_mul(a); }
#endif
int use2(int a) { return far_twice(a) - far_add(1, a); }
__attribute__((section(".far"))) int back(int a) { return near_mul(a) + 5; }
/* A function of the source that is nothing but a jump to another one is not a stub: it has
   an address of its own, and the program tells the two apart. */
int twin(int a) { return near_mul(a); }
int is_twin(int (*f)(int)) { return f == twin; }
int via(int k, int a) { return (k ? twin : near_mul)(a) + is_twin(k ? twin : near_mul); }
void _start(void) { for (;;) {} }
