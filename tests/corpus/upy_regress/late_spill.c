struct record {
    unsigned v0, v1, v2, v3, v4, v5;
    unsigned value, valid;
};

extern unsigned ready(void);
extern unsigned sample(unsigned);
extern void emit(unsigned);

__attribute__((noinline)) static void collect(struct record *r) {
    r->value = (r->valid ? r->value : 0) + sample(r->v0);
    r->valid = 1;
}

unsigned record_last(unsigned n) {
    struct record r;
    r.v0 = r.v1 = r.v2 = r.v3 = r.v4 = r.v5 = n;
    r.valid = 0;
    while (n) {
        if (n == 2 && ready()) {
            collect(&r);
        }
        emit(r.v0 + r.v1 + r.v2 + r.v3 + r.v4 + r.v5 + (r.valid ? r.value : 0));
        n--;
    }
#if MUTANT
    return r.valid ? r.value + 1 : 0;
#else
    return r.valid ? r.value : 0;
#endif
}
