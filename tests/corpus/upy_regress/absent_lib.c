/* One object of a program verified without the other (absent_app.c): `probe` is defined
 * in the source but the image only refers to it. */
int probe(const char *path);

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
