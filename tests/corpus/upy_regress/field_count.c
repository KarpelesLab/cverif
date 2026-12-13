typedef struct {
    unsigned key;
    unsigned index;
} Entry;
typedef struct {
    unsigned count;
    const Entry *entries;
} Table;

static inline int present(const Table *t, unsigned i) {
    return t->entries[i].key && t->entries[i].key != 2;
}

void compact(const Table *t, unsigned short *out) {
    for (unsigned i = 0; i < t->count; ++i) {
        if (present(t, i)) {
            unsigned key = t->entries[i].key;
#if MUTANT
            ++key;
#endif
            out[t->entries[i].index] = key;
        }
    }
}
