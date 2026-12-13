typedef struct {
    unsigned count;
} Table;

typedef union {
    Table table;
    unsigned short parts[2];
} Overlay;

typedef struct {
    union {
        unsigned count;
        unsigned short parts[2];
    };
} Header;

#if MUTANT
#define VALUE(t) (7 + ((t)->count >> 31))
#else
#define VALUE(t) 7
#endif

// On little-endian ARM, clearing parts[1] can change count from
// 0x80000001 to 1, so a one-element output array can suffice.
unsigned named(Overlay *u, Table *t, unsigned short *out, unsigned i, unsigned flags) {
    if (flags & 1) ++flags;
    if (flags & 2) ++flags;
    for (; i < t->count; ++i) {
        out[i] = VALUE(t);
        u->parts[1] = 0;
    }
    return flags;
}

unsigned anonymous(Header *t, unsigned short *out, unsigned i, unsigned flags) {
    if (flags & 1) ++flags;
    if (flags & 2) ++flags;
    for (; i < t->count; ++i) {
        out[i] = VALUE(t);
        t->parts[1] = 0;
    }
    return flags;
}
