/* Four entries per byte. A free run may cross the byte boundary. */
unsigned reserve(const unsigned char *tags, unsigned n, unsigned bytes) {
    unsigned need = (bytes + 15) >> 4;
    if (!need) {
        return ~0u;
    }
    unsigned run = 0;
    for (unsigned i = 0; i < n; ++i) {
        unsigned slots = tags[i];
#define TRY(k, result)                               \
        if (slots & (3u << (2 * (k)))) {             \
            run = 0;                                 \
        } else if (++run >= need) {                  \
            return i * 4 + (result);                 \
        }
#if MUTANT == 1
        TRY(0, 1)
#else
        TRY(0, 0)
#endif
        TRY(1, 1)
#if MUTANT == 2
        TRY(2, 3)
#else
        TRY(2, 2)
#endif
        TRY(3, 3)
    }
    return ~0u;
}
