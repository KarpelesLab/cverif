/* The first call is expanded before strlen, which the early exit skips.
   The second call still reaches the same helper out of line (#233). */
extern __SIZE_TYPE__ strlen(const char *);

__attribute__((noinline)) unsigned half(unsigned n) {
    return n >> 1;
}

unsigned select_length(unsigned n, const char *name) {
#ifdef EXPANDED
    if (n < 2)
        return MUTANT == 1 ? 1 : 0;
    unsigned i = n >> 1;
    unsigned len = strlen(name);
    return i + half(len) + (MUTANT == 2);
#else
    unsigned len = strlen(name);
    unsigned i = half(n);
    if (!i)
        return 0;
    return i + half(len);
#endif
}
