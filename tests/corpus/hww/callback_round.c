/* The compiler turns the clamp and signed division into a mask and an
 * unsigned division before calling the callback (#138). An unrelated
 * function that could be the callback has a helper inlined. */
typedef unsigned u;
u __stack_chk_guard, frequency, start, total;
volatile u counter;
u (*callback)(u);

void __attribute__((noreturn)) __stack_chk_fail(void)
{
    for (;;)
        ;
}

u __attribute__((noinline)) tick(void) { return counter; }
u convert(u x) { return x / (frequency / 1000); }
u estimate() { return convert(3456700u); }

u relay(void)
{
    u now = tick();
    if (callback) {
        int diff = (int)total - (int)(now - start);
#ifdef LOWERED
        u positive = (u)diff & ~(u)(diff >> 31);
        return callback((positive + 500u) / 1000u + MUTANT);
#else
        if (diff < 0)
            diff = 0;
        return callback((diff + 500) / 1000);
#endif
    }
    return 0;
}
