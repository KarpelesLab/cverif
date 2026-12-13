/* A store through a pointer argument before a loop that then reads a global structure: what
 * the code before the loop says about the pointer (that it is not one of the fields the loop
 * reads, that it is not in a table of constants) has to hold in every round of the loop.  The
 * shape of a heap's statistics (MicroPython's gc_info_fast). */
typedef unsigned int u32;
typedef unsigned char u8;

typedef struct {
    u32 total, used, free;
} stats_t;

typedef struct {
    u8 *table;
    u32 len;
    char *start, *end;
} pool_t;

pool_t the_pool;

static const u8 weights[16] = {2, 1, 1, 1, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0};

/* The total is stored before the loop; the loop reads the pool's length and table again in
 * every round. */
void stats_static(stats_t *st) {
    pool_t *p = &the_pool;
    u32 n = 0;
#if MUTANT != 1
    st->total = p->end - p->start;
#endif
#if MUTANT == 1
    u32 len = p->len; /* read before the store: differs where `st` is the pool's length,
                         which only the rules on types rule out (the compiler may not move
                         the read back after the store) */
    __asm__ volatile("" ::: "memory");
    st->total = p->end - p->start;
    for (u32 i = 0; i < len; i++) {
#else
    for (u32 i = 0; i < p->len; i++) {
#endif
        u8 b = p->table[i];
        n += weights[b & 0xf] + weights[b >> 4];
    }
    st->free = n;
}

/* The same with the table a local array the compiler keeps among the constants. */
void stats_local(stats_t *st) {
#if MUTANT == 2
    const u8 lut[16] = {2, 1, 1, 1, 1, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0}; /* one weight wrong */
#else
    const u8 lut[16] = {2, 1, 1, 1, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0};
#endif
    pool_t *p = &the_pool;
    u32 n = 0;
    st->total = p->end - p->start;
    for (u32 i = 0; i < p->len; i++) {
        u8 b = p->table[i];
        n += lut[b & 0xf] + lut[b >> 4];
    }
    st->free = n * 16;
    st->used = st->total - st->free;
}

/* A constant stored first, the bytes of the table summed. */
#ifdef INLINE_WITNESSES
static inline __attribute__((always_inline))
#endif
void stats_sum(stats_t *st) {
    pool_t *p = &the_pool;
    u32 n = 0;
    st->total = 5;
    for (u32 i = 0; i < p->len; i++) {
#if MUTANT == 3
        n += p->table[i] + (i == 300); /* wrong only far into the loop */
#else
        n += p->table[i];
#endif
    }
    st->free = n;
}

/* The pool passed in: nothing about where it lies but what the types say. */
void stats_param(stats_t *st, pool_t *p) {
    u32 n = 0;
#if MUTANT != 4
    st->total = 5;
#endif
    for (u32 i = 0; i < p->len; i++)
        n += p->table[i];
#if MUTANT == 4
    st->total = 5; /* stored after the bytes that may be its own were read */
#endif
    st->free = n;
}
