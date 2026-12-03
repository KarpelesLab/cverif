/* Second copy of `foo` in the image.  MUTANT 2: not the same function. */
#ifndef MUTANT
#define MUTANT 0
#endif
int foo_b(int x) {
#if MUTANT == 2
    return x * 3 + 2;
#else
    return x * 3 + 1;
#endif
}

/* `scale` as a compiler specialises it for callers that pass 5: the second argument is
   not read. */
int scale_b(int x, int k) {
    (void)k;
    return (x + 1) * 5;
}
