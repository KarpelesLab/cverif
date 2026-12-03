/* Functions called without a declaration (built as C89). */
int g;

int implicit(int x) {
#if MUTANT == 1
    return undeclared_fn(x, 4) + 1;
#else
    return undeclared_fn(x, 3) + 1;
#endif
}
void implicit_twice(char *p) {
    g = other_fn(p);
    other_fn(p, g);
}
