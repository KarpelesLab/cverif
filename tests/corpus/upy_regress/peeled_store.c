/* GCC reuses the first empty byte from the scan, writing it before the
 * backward target. Subsequent iterations reload the pointer and the byte. */
struct bitmap {
    unsigned char *flags;
};

unsigned mark_rest(struct bitmap *m, unsigned n) {
    unsigned pos = 0;
    while (pos < n && m->flags[pos >> 3]) {
        ++pos;
    }
    for (unsigned i = pos; i < n; ++i) {
#if MUTANT
        m->flags[i >> 3] |= (i == pos ? 1u : 2u) << (i & 7);
#else
        m->flags[i >> 3] |= 1u << (i & 7);
#endif
    }
    return pos;
}
