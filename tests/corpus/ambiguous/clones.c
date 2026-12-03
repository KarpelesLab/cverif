/* A private function a compiler may specialise per caller (`mix.constprop.0`, `.1`): several
   pieces of code under one source name, each right only for the callers that reach it. */
#ifndef MUTANT
#define MUTANT 0
#endif
int bar(int);

static __attribute__((noinline)) int mix(int x, int k, int m) {
    int r = 0;
    for (int i = 0; i < 4; i++)
        r += bar(x + i * k) % m;
    return r * k + m;
}

int by_three(int x) { return mix(x, 3, 7); }
int by_five(int x) { return mix(x, MUTANT == 1 ? 6 : 5, 9); }
int by_any(int x, int k) { return mix(x, k, 7) + 1; }
