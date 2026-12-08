/* The fortified routines, as a C library has them: the binary's calls run this code. */
void *memcpy(void *, const void *, unsigned);
char *strcpy(char *, const char *);
void *__memcpy_chk(void *d, const void *s, unsigned n, unsigned size) {
    if (n > size)
        __builtin_trap();
    return memcpy(d, s, n);
}
char *__strcpy_chk(char *d, const char *s, unsigned size) {
    unsigned n = 0;
    while (s[n])
        n++;
    if (n >= size)
        __builtin_trap();
    return strcpy(d, s);
}
