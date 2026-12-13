extern void fill(unsigned *, unsigned *);
extern void send(unsigned);

unsigned scan(unsigned n) {
    unsigned a = 0, b = 0;
    fill(&a, &b);
    for (unsigned i = 0; i < n; ++i) {
        unsigned first = (unsigned)&a + i;
        unsigned second = (unsigned)&b + i;
        // From the second iteration, compare bit 2 of both addresses
        // before making any call that could bind them again.
#if MUTANT
        if (i != 0 && ((first ^ second) & 4) == 0) {
#else
        if (i != 0 && ((first ^ second) & 4) != 0) {
#endif
            send(a);
        }
        fill(&a, &b);
    }
    return a + b;
}
