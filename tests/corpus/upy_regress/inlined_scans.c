/* Each pass selects a bit and may skip the call to weight. */
__attribute__((noinline)) unsigned weight(unsigned x) {
    return 3 * x;
}

static inline __attribute__((always_inline))
unsigned scan(unsigned counts, const unsigned *p) {
    unsigned sum = 0;
#if MUTANT
#define ITEM(x) ((x) + 1)
#else
#define ITEM(x) (x)
#endif
#define SCAN(shift, mask) \
    for (unsigned i = 0; i < ((counts >> (shift)) & 15); i++) { \
        if (p[i] & (mask)) { \
            sum += weight(ITEM(p[i] | (mask))); \
        } \
    }
    SCAN(1, 1)
    SCAN(2, 2)
    SCAN(4, 4)
    SCAN(8, 8)
    SCAN(16, 16)
    SCAN(24, 32)
    return sum;
}

unsigned gather(unsigned counts, const unsigned *p) {
    return scan(counts, p);
}
