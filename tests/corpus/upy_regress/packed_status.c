// Each cell of a packed table is a two-bit status. Keep counts and
// maxima at the boundaries between runs, looking ahead one cell.
struct table {
    const unsigned char *cells;
    unsigned bytes;
};
struct stats {
    unsigned total, used, empty, longest_gap, singles, pairs, longest;
};
struct { struct table area; } state;
#define get(i) ((t->cells[(i) / 4] >> (2 * ((i) % 4))) & 3)
void scan(struct stats *s) {
    s->total = 0;
    s->used = 0;
    s->empty = 0;
    s->longest_gap = 0;
    s->singles = 0;
    s->pairs = 0;
    s->longest = 0;
    struct table *t = &state.area;
    s->total += t->bytes;
    _Bool done = 0;
    for (unsigned i = 0, len = 0, gap = 0; !done;) {
        unsigned kind = get(i);
        switch (kind) {
            case 0:
#ifdef MUTANT
                s->empty += 2;
#else
                ++s->empty;
#endif
                ++gap;
                len = 0;
                break;
            case 1:
                ++s->used;
                len = 1;
                break;
            case 2:
                ++s->used;
                ++len;
                break;
            case 3: break;
        }
        ++i;
        done = i == t->bytes * 4;
        if (!done) kind = get(i);
        if (done || kind == 0 || kind == 1) {
            if (len == 1) ++s->singles;
            else if (len == 2) ++s->pairs;
            if (len > s->longest) s->longest = len;
            if (done || kind == 1) {
                if (gap > s->longest_gap) s->longest_gap = gap;
                gap = 0;
            }
        }
    }
    s->used *= 16;
    s->empty *= 16;
}
