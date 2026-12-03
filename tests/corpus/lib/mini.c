/* A small C library, part of the image and not of the source given to the verifier.
   MUTANT: 0 correct; 1 memset fills one byte less; 2 strlen counts the terminator;
   3 memcpy copies backwards from the wrong end (one byte short). */
typedef unsigned int size_t;
#ifndef MUTANT
#define MUTANT 0
#endif
void *memset(void *d, int c, size_t n) {
    unsigned char *p = d;
#if MUTANT == 1
    if (n) n--;
#endif
    while (n--) *p++ = (unsigned char)c;
    return d;
}
void *memcpy(void *restrict d, const void *restrict s, size_t n) {
    unsigned char *p = d;
    const unsigned char *q = s;
#if MUTANT == 3
    if (n) n--;
#endif
    while (n--) *p++ = *q++;
    return d;
}
size_t strlen(const char *s) {
    const char *e = s;
    while (*e) e++;
#if MUTANT == 2
    return e - s + 1;
#else
    return e - s;
#endif
}
char *strchr(const char *s, int c) {
    for (;; s++) {
        if (*s == (char)c) return (char *)s;
        if (!*s) return 0;
    }
}
