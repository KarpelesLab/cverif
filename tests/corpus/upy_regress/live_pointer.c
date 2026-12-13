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
