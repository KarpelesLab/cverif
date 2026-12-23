/* The program's own memcmp, strcmp, strcpy and strchr, as plain loops.  SIGN: the
 * comparisons return -1 and 1 where they otherwise return the difference of the two bytes
 * (C gives the value its sign and no more).
 * MUTANT 1: memcmp compares n - 1 bytes; 2: memcmp compares the bytes as signed char;
 * 3: strcmp compares them as signed char; 4: strcmp goes on past a terminator that another
 * byte follows; 5: strcpy leaves the terminator out; 6: strchr does not find the
 * terminator; 7: strchr does not convert its argument to char. */
typedef unsigned int size_t;

#if MUTANT == 2
typedef signed char mem_byte;
#else
typedef unsigned char mem_byte;
#endif
#if MUTANT == 3
typedef signed char str_byte;
#else
typedef unsigned char str_byte;
#endif

#if SIGN
#define ORDER(x, y) ((x) < (y) ? -1 : 1)
#else
#define ORDER(x, y) ((x) - (y))
#endif

int memcmp(const void *a, const void *b, size_t n) {
    const mem_byte *p = a, *q = b;
#if MUTANT == 1
    for (; n > 1; n--, p++, q++) {
#else
    for (; n; n--, p++, q++) {
#endif
        if (*p != *q) return ORDER(*p, *q);
    }
    return 0;
}

int strcmp(const char *a, const char *b) {
    for (;; a++, b++) {
        str_byte x = (str_byte)*a, y = (str_byte)*b;
        if (x != y) return ORDER(x, y);
#if MUTANT == 4
        if (!x && !a[1]) return 0;
#else
        if (!x) return 0;
#endif
    }
}

char *strcpy(char *d, const char *s) {
    char *p = d;
#if MUTANT == 5
    while (*s) *p++ = *s++;
#else
    while ((*p++ = *s++)) {
    }
#endif
    return d;
}

char *strchr(const char *s, int c) {
#if MUTANT == 6
    for (; *s; s++) {
        if (*s == (char)c) return (char *)s;
    }
    return 0;
#else
    for (;; s++) {
#if MUTANT == 7
        if (*s == c) return (char *)s;
#else
        if (*s == (char)c) return (char *)s;
#endif
        if (!*s) return 0;
    }
#endif
}
