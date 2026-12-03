/* Division through the run-time routines; see divmod.S for the routines' names. */
unsigned q(unsigned a, unsigned b) { return a / b; }
unsigned r(unsigned a, unsigned b) { return a % b; }
unsigned qr(unsigned a, unsigned b) {
#if MUTANT == 1
    return a / b - a % b;
#else
    return a / b + a % b;
#endif
}
int sq(int a, int b) { return a / b; }
int sr(int a, int b) {
#if MUTANT == 2
    return a / b;
#else
    return a % b;
#endif
}
