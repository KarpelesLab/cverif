struct item { unsigned flags, value; };
unsigned *find_value(unsigned *status, unsigned n, struct item *items) {
    if (*status) {
        return 0;
    }
    unsigned *p = 0;
    for (unsigned i = 0; i < n; ++i) {
        if (items[i].flags != 0) {
#if MUTANT
            p = &items[i].flags;
#else
            p = &items[i].value;
#endif
        }
    }
    return p;
}
