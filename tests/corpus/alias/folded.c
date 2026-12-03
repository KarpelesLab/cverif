/* Functions with the same body: the compiler may make one a jump to the other (gcc
   -fipa-icf) and the linker may keep a single copy for both names (--icf). */
extern int ext(int);
int f1(int x) { return ext(x) * 3 + 1; }
int f2(int x) { return ext(x) * 3 + 1; }
static int s1(int x) { return (x ^ 0x1234) * 9; }
static int s2(int x) { return (x ^ 0x1234) * 9; }
int g1(int x) { return f1(x) + 2; }
int g2(int x) {
#if MUTANT == 1
    return f2(x) + 3;
#else
    return f2(x) + 2;
#endif
}
int h(int x) { return f1(x) - f2(x + 1); }
int t1(int x) { return s1(x) + 1; }
int t2(int x) {
#if MUTANT == 2
    return s2(x + 2);
#else
    return s2(x + 1);
#endif
}
int (*p1(void))(int) { return f1; }
int (*p2(void))(int) { return f2; }
int (*q1(void))(int) { return s1; }
int (*q2(void))(int) { return s2; }
#ifndef NO_SAME
/* Distinct functions compare unequal in C; a linker folding them makes that false. */
int same(void) { return f1 == f2; }
#endif
int cmp(int (*p)(int)) { return p == f2 ? 7 : 9; }
