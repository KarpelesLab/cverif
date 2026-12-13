/* Skip five variable-length fields and use the next byte as a
 * destination offset. Fill missing entries and return the end. */
static inline __attribute__((always_inline))
const unsigned char *skip(const unsigned char *p) {
    while (*p++ & 128) {
    }
    return p;
}

static inline __attribute__((always_inline))
unsigned *copy(unsigned *d, const unsigned *s, const unsigned char *p, unsigned n) {
    p = skip(p);
    p = skip(p);
    p = skip(p);
    p = skip(p);
    p = skip(p);
    d += *p;
    for (unsigned i = n; i; --i, d++, s--) {
        if (!*d) {
#if MUTANT
            *d = *s + 1;
#else
            *d = *s;
#endif
        }
    }
    return d;
}

unsigned *copy_at(unsigned *d, const unsigned *s, const unsigned char *p, unsigned n) {
    if (!n) {
        return d;
    }
    return copy(d, s, p, n);
}
