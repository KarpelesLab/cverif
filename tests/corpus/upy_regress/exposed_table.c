struct table {
    unsigned short initial;
    unsigned bits : 8;
    unsigned count;
    unsigned *entries;
};
extern unsigned short *prepare(struct table *);
void write_table(void) {
    struct table t;
    unsigned short *out = prepare(&t);
    for (unsigned i = 0; i < t.count; i++) {
#if MUTANT
        out[i] = t.entries[i] + 1;
#else
        out[i] = t.entries[i];
#endif
    }
}

/* A compatible member of the exposed object can still be written. */
unsigned changed(void) {
    struct table t;
    unsigned short *out = prepare(&t);
    unsigned before = t.initial;
    *out = 0;
#if MUTANT
    return 0;
#else
    return before != t.initial;
#endif
}

struct slot {
    unsigned short key;
    unsigned short value;
    unsigned flags;
};
struct registry {
    unsigned version;
    struct slot slots[3];
};
extern short *choose(struct registry *);

/* The last element of the strided array is a possible target. Signed
 * and unsigned versions of the same scalar type may alias each other. */
unsigned update_last(void) {
    struct registry r;
    short *out = choose(&r);
    r.slots[2].value = 3;
    *out = 7;
#if MUTANT
    return 3;
#else
    return r.slots[2].value;
#endif
}
