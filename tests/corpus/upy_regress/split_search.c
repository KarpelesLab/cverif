// The first differing byte and the later differing bytes take different
// paths. GCC can also give an empty search set its own loop.
typedef unsigned char byte;
extern int memcmp(const void *, const void *, unsigned);

static inline const byte *find(const byte *p, unsigned n, const byte *key, unsigned k) {
    if (n >= k) {
        unsigned i = 0;
        for (;;) {
            if (!memcmp(p + i, key, k)) return p + i;
            if (i == n - k) break;
            ++i;
        }
    }
    return 0;
}

struct span {
    const byte *ptr;
    unsigned n;
};

unsigned scan(unsigned mode, const struct span *a, const struct span *allowed) {
    const byte *values = allowed->ptr, *s = a->ptr;
    unsigned count = allowed->n, n = a->n;
    unsigned first = 0, last = 0, i = 0;
    _Bool seen = 0;
    int step = 1;
    if (mode == 1) {
        i = n - 1;
        step = -1;
    }
    for (unsigned len = n; len; --len) {
        if (!find(values, count, s + i, 1)) {
            if (!seen) {
                seen = 1;
                first = i;
                if (!mode) {
                    last = n - 1;
                    break;
                }
                if (mode == 1) {
                    first = 0;
                    last = i;
                    break;
                }
            }
#ifdef MUTANT
            last = i + 1;
#else
            last = i;
#endif
        }
        i += step;
    }
    if (!seen) return 0;
    return last - first + 1;
}
