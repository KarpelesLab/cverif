static inline __attribute__((always_inline))
unsigned *search(unsigned short n, unsigned *a) {
    unsigned *p = 0;
    for (int i = n - 1; i >= 0; i--) {
        if (a[i] & 2) {
            break;
        }
#if MUTANT == 1
        if (!p && a[i] == 0) {
#elif MUTANT == 2
        if (a[i] == 1) {
#else
        if (!p && a[i] == 1) {
#endif
            p = &a[i];
        }
    }
    return p;
}

unsigned *find(unsigned short n, unsigned *a, unsigned m) {
    unsigned *p = 0;
    for (unsigned j = 0; j < m; ++j) {
        p = search(n, a);
        if (p) {
            break;
        }
        ++a;
    }
    return p;
}
