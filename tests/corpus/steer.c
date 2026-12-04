/* Loops that a blind search for a path round them does not reach within the budget: behind
   many checks that each either fail (a call that does not return) or go on, inside a macro's
   `do { ... } while (0)`, inside a helper the compiler puts inline.  Induction finds its path
   round them by steering the source towards the loop (`verify::loops::search`).  Each MUTANT
   changes one function of the binary. */
void fail(int) __attribute__((noreturn));
void note(int);

struct rec {
    unsigned char kind, flags, width, depth;
    unsigned short len, cap;
    int base, step;
    const int *items;
};

#define CHECK(c, code)                                                                         \
    do {                                                                                       \
        if (!(c))                                                                              \
            fail(code);                                                                        \
    } while (0)

/* The loop is behind eight checks, each of which may fail.  1: the last element is left out.
   2: the sum is taken one step too far on the way out. */
int s_checked(const struct rec *r) {
    CHECK(r->kind == 3, 1);
    CHECK(r->flags & 1, 2);
    CHECK(r->width >= 2, 3);
    CHECK(r->depth < 9, 4);
    CHECK(r->len <= r->cap, 5);
    CHECK(r->base != 0, 6);
    CHECK(r->step > 0, 7);
    CHECK(r->items != 0, 8);
    int sum = r->base;
#if MUTANT == 1
    for (unsigned i = 0; i + 1 < r->len; i++)
#else
    for (unsigned i = 0; i < r->len; i++)
#endif
        sum += r->items[i] * r->step;
    if (r->flags & 2)
        note(sum);
#if MUTANT == 2
    if (r->flags & 4)
        sum += r->step;
#endif
    return sum;
}

/* Two loops one after the other, each behind checks of its own.  3: the second loop counts
   down one too far. */
int s_two(const struct rec *r, int *out) {
    CHECK(r->kind == 1 || r->kind == 2, 10);
    CHECK(r->width != 0, 11);
    CHECK(r->depth != 0, 12);
    int n = 0;
    for (unsigned i = 0; i < r->len; i++)
        if (r->items[i] > r->base)
            n++;
    CHECK(r->cap >= r->len, 13);
    CHECK(r->step != 0, 14);
#if MUTANT == 3
    for (int j = r->depth; j >= 0; j--)
#else
    for (int j = r->depth; j > 0; j--)
#endif
        out[j - 1] = n * j;
    return n;
}

static inline unsigned count_set(unsigned x) {
    unsigned n = 0;
    while (x) {
        x &= x - 1;
        n++;
    }
    return n;
}

/* A loop in a helper inline in the binary, behind checks.  4: the helper's count is off by one
   for odd inputs. */
unsigned s_inline(const struct rec *r) {
    CHECK(r->kind != 0, 20);
    CHECK(r->width < 32, 21);
    CHECK(r->depth > 1, 22);
    CHECK(r->len != 7, 23);
    unsigned x = (unsigned)r->base ^ (unsigned)r->step;
#if MUTANT == 4
    return count_set(x) + (x & 1);
#else
    return count_set(x);
#endif
}
