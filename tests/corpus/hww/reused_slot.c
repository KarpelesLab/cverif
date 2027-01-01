typedef struct { unsigned n; unsigned *buf; } Pair;
void read_input(Pair *);
void init(Pair *);
unsigned use(unsigned *, unsigned *);
unsigned finish(Pair *);

unsigned reuse(void) {
    unsigned saved[2];
    for (unsigned i = 0; i < 2; ++i) {
        Pair value;
        read_input(&value);
        saved[i] = *value.buf;
    }
    Pair current = {0};
    init(&current);
    if (!use(current.buf, saved)) return 0;
#ifdef CHANGE_CURRENT
    current.n = 0;
#endif
    return finish(&current);
}

unsigned reenter(void) {
    unsigned sum = 0;
    for (unsigned i = 0; i < 2; ++i) {
        {
            Pair part = {0};
            read_input(&part);
#ifdef CHANGE_SECOND
            if (i == 1) part.n = 0;
#endif
            sum += part.n;
        }
    }
    return sum;
}
