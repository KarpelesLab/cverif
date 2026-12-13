struct input { unsigned a, b; };
struct state { unsigned mode, arg; };
extern void out(unsigned a);
extern void shift(unsigned, unsigned);
extern void add(struct state *, unsigned);

static inline void process(struct state *s, unsigned a) {
    if (s->mode == 1) shift(s->arg, a);
    else add(s, a);
}

void walk(struct state *s, struct input **v, unsigned n) {
    for (unsigned i = 0; i < n; ++i) {
        struct input *x = v[i];
        unsigned key = x->a >> 4;
        out(key);
        if (!x->b) {
            process(s, key);
        } else {
#if MUTANT
            process(s, x->b >> 3);
#else
            process(s, x->b >> 4);
#endif
        }
    }
}
