/* Shapes the prover used to give up on, or that had no meaning in the source model. */
typedef unsigned int u32;
typedef __SIZE_TYPE__ size_t;
void *memcpy(void *, const void *, size_t);

/* Division rounding towards minus infinity: the compiler tests a sign by shifting it across
   the word and masking with it, and adds `~d` where the source subtracts d and 1. */
int floor_div(int n, int d) {
    if (n >= 0) {
        if (d < 0) {
#if MUTANT == 1
            n += -d + 1;
#else
            n += -d - 1;
#endif
        }
    } else if (d >= 0) {
#if MUTANT == 2
        n += -d - 1;
#else
        n += -d + 1;
#endif
    }
    return n / d;
}

int not_in_sum(int a, int b) {
#if MUTANT == 3
    return (a + ~b) / 3 + (a - b) / 3;
#else
    return (a + ~b) / 3 + (a - b - 1) / 3;
#endif
}

/* A local array filled from two places and handed to a callee: where the binary keeps it
   must be aligned as the source's array is. */
u32 sink(u32 n, const u32 *v);
struct pre {
    u32 n;
    u32 v[];
};
u32 gather(const struct pre *p, u32 n, const u32 *more) {
    u32 all[5];
    if (p->n + n > 5)
        return 0;
    memcpy(all, p->v, p->n * sizeof(u32));
#if MUTANT == 4
    memcpy(all + p->n, more, n * sizeof(u32) + 1);
#else
    memcpy(all + p->n, more, n * sizeof(u32));
#endif
    return sink(p->n + n, all);
}
