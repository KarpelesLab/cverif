// Two chains of alternatives in a loop surrounding an inlined loop.
// Together they exceed the branch depth for a step around the outer
// loop. A cut where the chains meet separates the two sets of paths.
struct stream { unsigned ch; };
extern void advance(struct stream *);
extern unsigned kind(unsigned);

static inline __attribute__((always_inline)) void skip(struct stream *s) {
    do {
        advance(s);
    } while (s->ch == 32);
}

#define TRY(base, i) if (kind(t + ((base) + (i)))) n += (i) + 1
#define THREE(base, i) TRY(base, i); else TRY(base, (i) + 1); else TRY(base, (i) + 2)
#define NINE(base, i) THREE(base, i); else THREE(base, (i) + 3); else THREE(base, (i) + 6)

unsigned read_stream(struct stream *s) {
    unsigned n = 0;
    while (s->ch) {
        skip(s);
        unsigned t = s->ch;
        NINE(0, 0);
        else NINE(0, 9);
        else NINE(0, 18);
        else NINE(0, 27);
        else THREE(0, 36);

#ifdef MUTANT
        NINE(51, 0);
#else
        NINE(50, 0);
#endif
        advance(s);
    }
    return n;
}
