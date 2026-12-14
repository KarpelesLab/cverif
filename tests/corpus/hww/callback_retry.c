/* A call with unknown side effects, followed by an indirect sibling call.
 * When the build options are missing, a retry must preserve that uncertainty
 * rather than selecting an unrelated callback with an inlined helper (#138). */
#ifndef MUTANT
#define MUTANT 0
#endif
typedef unsigned u;
u __stack_chk_guard, frequency;
u (*callback)(u);
extern u next(void);

void __attribute__((noreturn)) __stack_chk_fail(void)
{
    for (;;)
        ;
}

u __attribute__((noinline)) tick(void) { return next(); }
u convert(u x) { return x / (frequency / 1000); }
u estimate() { return convert(3456700u); }

u relay(void)
{
    u now = tick();
    if (callback)
        return callback(now + MUTANT);
    return 0;
}
