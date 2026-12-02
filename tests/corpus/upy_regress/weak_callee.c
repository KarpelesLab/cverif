/* A weak function may be replaced at link time: its callers are compared with it as a
 * call.  A caller whose binary differs after such a call must still be reported (it was
 * accepted: the attempt stopped at the unexpected call and nothing was concluded). */
__attribute__((weak)) int probe(const char *path) {
    (void)path;
    return 0;
}

int exists(const char *path) {
#if MUTANT == 1
    return probe(path) == 0;
#else
    return probe(path) != 0;
#endif
}

int either(const char *a, const char *b) {
    return exists(a) || probe(b) == 2;
}
