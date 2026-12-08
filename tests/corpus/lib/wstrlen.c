/* strlen a word at a time (the C library's, not the program's: its source is not given to
 * cverif).  MUTANT 4: reads the word after the one with the terminator; 5: stores to the
 * string; 6: one too many for a string of 5. */
typedef unsigned int size_t;
typedef unsigned int uintptr_t;
typedef unsigned int uint32_t;

size_t strlen(const char *s) {
    const char *p = s;
    while ((uintptr_t)p & 3) {
        if (!*p) return p - s;
        p++;
    }
    const uint32_t *w = (const uint32_t *)p;
    for (;;) {
        uint32_t v = *w;
        if ((v - 0x01010101u) & ~v & 0x80808080u) break;
        w++;
    }
#if MUTANT == 4
    volatile uint32_t next = w[1];
    (void)next;
#endif
    p = (const char *)w;
    while (*p) p++;
#if MUTANT == 5
    *(volatile char *)p = 0;
#endif
#if MUTANT == 6
    if (p - s == 5) return 6;
#endif
    return p - s;
}
