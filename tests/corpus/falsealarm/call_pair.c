/* Keep the two calls visible at -Os. Expanding the loop in limit()
 * instead of comparing the calls exhausts the path budget (#150). */
extern int pick(void);
extern void expired(void);
extern void other(void);
static volatile unsigned ticks;

__attribute__((noipa)) unsigned current(void) {
    return ticks;
}
__attribute__((noipa)) unsigned limit(void) {
    unsigned value = ticks;
    while (!value) value = ticks;
    return value;
}

void observe(void) {
    if (!limit()) return;
#if MUTANT == 1
    if (current() > limit()) {
#else
    if (current() >= limit()) {
#endif
        if (pick()) expired();
        else other();
    }
}

/* Distinct full expressions require a particular call order. */
extern unsigned sample(void);
extern unsigned quota(void);
int ordered(void) {
#if MUTANT == 2
    unsigned a = quota();
    unsigned b = sample();
#else
    unsigned b = sample();
    unsigned a = quota();
#endif
    return b >= a;
}
