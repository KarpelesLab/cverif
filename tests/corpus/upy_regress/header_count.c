typedef struct {
    unsigned count;
} Table;

unsigned header_count(const Table *t, unsigned short *out, unsigned i, unsigned flags) {
    if (flags & 1) {
        ++flags;
    }
    if (flags & 2) {
        ++flags;
    }
again:
    ++i;
    if (i < t->count) {
        out[i] = 7;
        goto again;
    }
#if MUTANT
    return flags + (t->count == 0xffffffffu);
#else
    return flags;
#endif
}
