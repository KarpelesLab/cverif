/* Scanning back from the end of a buffer: compilers turn `--s >= str`, with `s` starting at
   `str + len`, into a test of the sign of the count, which is the same thing only because
   no object is larger than PTRDIFF_MAX bytes. */
unsigned lookup(const char *, unsigned);
int is_word(unsigned);

unsigned scan_back(const char *str, unsigned len) {
    const char *top = str + len;
    for (const char *s = top; --s >= str;) {
        if (!(is_word((unsigned char)*s) || *s == '_' || *s == '.')) {
#if MUTANT == 1
            str = s;
#else
            str = s + 1;
#endif
            break;
        }
    }
    const char *start = str;
    while (str < top && *str != '.') {
        ++str;
    }
#if MUTANT == 2
    if (str != top) {
#else
    if (str == top) {
#endif
        return 0;
    }
    return lookup(start, (unsigned)(str - start));
}

/* The same with wider elements. */
unsigned last_set(const unsigned short *v, unsigned n) {
    for (const unsigned short *p = v + n; --p >= v;) {
#if MUTANT == 3
        if (*p > 1) {
#else
        if (*p) {
#endif
            return (unsigned)(p - v) + 1;
        }
    }
    return 0;
}
