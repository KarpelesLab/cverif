/* An unbounded scan beside a short scan in a nested inline helper.
 * GCC can use equality to stop the latter at its first excess count. */
extern int take_byte(unsigned char *p);
extern int more(void);
extern int finish(unsigned char *p, unsigned n);

static inline __attribute__((always_inline))
int read_bytes(unsigned char *p, unsigned *n) {
    unsigned limit = *n;
    *n = 0;
    do {
        ++*n;
#if MUTANT
        if (*n >= limit)
#else
        if (*n > limit)
#endif
            return 0;
        if (!take_byte(p))
            return 0;
    } while (*p++ & 128);
    return 1;
}

static inline __attribute__((always_inline))
int packet(void) {
    unsigned char bytes[10];
    unsigned n = sizeof(bytes);
    if (!read_bytes(bytes, &n))
        return 0;
    return finish(bytes, n);
}

static inline __attribute__((always_inline))
int drain(void) {
    while (more()) {
        if (!more())
            return 0;
    }
    return 1;
}

int scan(unsigned mode) {
    if (!mode)
        return drain();
    return packet();
}
