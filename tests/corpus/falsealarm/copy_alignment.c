extern void *memcpy(void *, const void *, __SIZE_TYPE__);
typedef struct { unsigned val[9]; } Block;
extern void fill(Block *);
extern void consume(const Block *);

/* Every caller passes &w. GCC uses LDMIA to copy the words (#151). */
__attribute__((noinline)) static void send(const Block *b) {
    Block v;
    memcpy(&v, b, sizeof v);
#if MUTANT == 1
    v.val[1] ^= 8;
#endif
    consume(&v);
}

void caller(void) {
    Block w;
    fill(&w);
    send(&w);
}

/* The same pointer type alone does not promise the alignment needed
 * for the mutant's multiple-register load. */
void unknown(const Block *b) {
    Block v;
#if MUTANT == 2
    v = *b;
#else
    memcpy(&v, b, sizeof v);
#endif
    consume(&v);
}
