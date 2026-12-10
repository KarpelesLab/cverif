/* strchr a word at a time, as newlib's (the C library's, not the program's: its source is
 * not given to cverif).  MUTANT 1: returns the byte after the one found; 2: the last byte
 * loop does not stop at the terminator; 3: it compares the next byte with the character;
 * 4: reads the word after the one it stops at; 5: the bytes before the first aligned word
 * are not compared with the character. */
typedef unsigned int uintptr_t;
typedef unsigned int uint32_t;

#define ZERO(v) (((v) - 0x01010101u) & ~(v) & 0x80808080u)

char *strchr(const char *s, int c) {
    unsigned char ch = (unsigned char)c;
    const unsigned char *p = (const unsigned char *)s;
    while ((uintptr_t)p & 3) {
#if MUTANT != 5
        if (*p == ch) return (char *)p;
#endif
        if (!*p) return 0;
        p++;
    }
    uint32_t mask = ch * 0x01010101u;
    const uint32_t *w = (const uint32_t *)p;
    for (;;) {
        uint32_t v = *w;
        if (ZERO(v) || ZERO(v ^ mask)) break;
        w++;
    }
#if MUTANT == 4
    volatile uint32_t next = w[1];
    (void)next;
#endif
    p = (const unsigned char *)w;
    for (;;) {
#if MUTANT == 3
        if (p[1] == ch) return (char *)p;
#else
        if (*p == ch) return (char *)(MUTANT == 1 ? p + 1 : p);
#endif
#if MUTANT != 2
        if (!*p) return 0;
#endif
        p++;
    }
}
