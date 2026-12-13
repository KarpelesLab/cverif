struct row { unsigned tag, count, items[]; };

extern unsigned mark(unsigned);
extern int acceptable(unsigned);
extern void reject(unsigned) __attribute__((noreturn));
extern unsigned prepare(unsigned, unsigned);

static inline __attribute__((always_inline)) unsigned lookup(const struct row *p, unsigned key) {
    for (unsigned i = 0; i < p->count; ++i) {
        if (p->items[i] == key) {
            return i;
        }
    }
    return ~0u;
}

static inline __attribute__((always_inline)) unsigned create(unsigned key, const struct row *p, unsigned options) {
    if (p->tag != 23 || !acceptable(options)) {
        reject(0);
    }
    unsigned n = p->count;
    for (unsigned i = 0; i < n; ++i) {
        if (!p->items[i]) {
            reject(0);
        }
        if (p->items[i] == key) {
            reject(1);
        }
    }
    unsigned v = prepare(key, n ? p->items[0] : 1);
    v += p->tag;
    if (v == key) {
        reject(3);
    }
    v += options;
    if (v == options) {
        reject(4);
    }
    if (n > 1) {
        reject(2);
    }
    return lookup(p, v);
}

unsigned make_record(const unsigned *args) {
#if MUTANT
    return create(mark(args[0] + 1), (const struct row *)args[1], args[2]);
#else
    return create(mark(args[0]), (const struct row *)args[1], args[2]);
#endif
}
