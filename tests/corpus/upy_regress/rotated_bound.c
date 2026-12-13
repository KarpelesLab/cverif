/* Keep both loop tests at the bottom in the GCC build. */
#pragma GCC optimize ("no-reorder-blocks")
extern unsigned length(unsigned value);
extern int skip(unsigned value);
extern void emit(unsigned n);

static void write_items(unsigned i, unsigned end) {
    for (; i < end; i++) {
        if (!skip(i)) {
            volatile unsigned bound = length(i);
            for (unsigned j = 0; j < bound; j++) {
                emit(i);
                emit(j);
                emit(i - j);
#if MUTANT
                emit(i + j + 1);
#else
                emit(i + j);
#endif
                emit(i);
            }
        }
    }
}

unsigned write_range(unsigned i, unsigned end) {
    while (i < end && skip(i)) {
        i++;
    }
    if (i != end) {
        write_items(i, end);
        return 1;
    }
    return 0;
}
