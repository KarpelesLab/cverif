// An escaped local has a fixed position in the frame. The test asks
// which half of an aligned doubleword holds bytes of that local.
extern void fill(unsigned *a);
extern void send(unsigned);
#if MUTANT
#define HALF 0
#else
#define HALF 4
#endif

unsigned scan(unsigned n) {
    unsigned item;
    fill(&item);
    for (unsigned i = 0; i < n; i++) {
        if (i >= 4 && i < 8 && (((unsigned)&item + i - 4) & 4) == HALF) {
            send(item);
        }
        fill(&item);
    }
    return item;
}
