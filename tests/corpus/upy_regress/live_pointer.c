extern unsigned *value(void);
unsigned sum_live(unsigned *p, unsigned n) {
    unsigned *a = p;
    unsigned *b = p;
    unsigned *c = p;
    unsigned *d = (n & 1) ? value() : p;
    unsigned total = *d + *a;
    for (unsigned i = 0; i < n; ++i) {
        total += b[i] + c[i];
    }
#if MUTANT
    return total;
#else
    return total + (d != 0);
#endif
}

/* On odd lengths the selected pointer can still be null. The load on
 * the other path proves it nonnull only on that path. */
unsigned sum_maybe(unsigned *p, unsigned n) {
    unsigned *d = (n & 1) ? value() : p;
    unsigned total = (n & 1) ? 0 : *d;
    for (unsigned i = 0; i < n; ++i) {
        total += p[i];
    }
#if MUTANT
    return total + 1;
#else
    return total + (d != 0);
#endif
}
