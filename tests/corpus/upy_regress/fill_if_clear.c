/* The integer constant in the mask is converted to unsigned. The
 * second loop can run only with that bit clear. */
unsigned fill_if_clear(const unsigned *p, unsigned *out, unsigned n) {
    unsigned flags = 0;
    while (*p) {
        flags ^= *p++;
    }
    if ((flags & 8) == 0) {
        for (unsigned i = 0; i < n; i++) {
#if MUTANT
            out[i] = i + 1;
#else
            out[i] = i;
#endif
        }
    }
    if ((flags & 8) != 0) {
        return 2;
    }
    return 1;
}
