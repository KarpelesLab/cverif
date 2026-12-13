/* The loop takes a pointer, other cases also take tagged values. Only
   after start returns can dereferencing the pointer rule a path out. */
struct data {
    unsigned len;
    unsigned items[];
};

extern void start(void);
extern void put(unsigned);
extern void other(void);
extern void empty(void);

void emit(unsigned p, unsigned kind) {
#if MUTANT == 1
    other();
#else
    start();
#endif
    if (p != 0 && (p & 3) == 0 && ((struct data *)p)->len == 0)
        return;
    switch (kind) {
        case 1: empty(); break;
        case 2: put(p); break;
        case 3: put(p + 1); break;
        case 4: put(p + 2); break;
        case 5: {
            struct data *d = (struct data *)p;
            unsigned n = d->len;
            for (unsigned i = 0; i < n; i++)
                put(d->items[i]);
            break;
        }
#if MUTANT == 2
        default: empty(); break;
#else
        default: other(); break;
#endif
    }
}
