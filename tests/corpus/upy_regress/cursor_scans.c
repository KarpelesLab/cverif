extern void announce(unsigned);

static inline __attribute__((always_inline))
unsigned total(const unsigned *p, unsigned n) {
    unsigned sum = 0;
    for (unsigned i = 0; i < n; ++i) {
        sum += p[i];
    }
    return sum;
}

static inline __attribute__((always_inline))
unsigned gather(unsigned *out, unsigned n, unsigned limit, unsigned width) {
    unsigned a = total(out, width);
    unsigned b = total(out + width, width);
    announce(a + b);

    unsigned *p = out;
    for (unsigned i = n; i; --i, ++p) {
        if (!*p) {
            *p = i;
        }
    }
    while (p < out + limit) {
#if MUTANT
        if (*p++ != 0) {
#else
        if (*p++ == 0) {
#endif
            return 7;
        }
    }
    announce(total(out, width));
    announce(total(out, n));
    return 11;
}

unsigned wrapper(unsigned *out, unsigned n, unsigned limit, unsigned width) {
    return gather(out, n, limit, width);
}
