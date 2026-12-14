/* Both followed functions return after one event, but only one has stored the result.
 * The binary may check the canary at the earlier return (issue #153). */
unsigned __stack_chk_guard;
void __attribute__((noreturn)) __stack_chk_fail(void)
{
    for (;;)
        ;
}

/* No prototype, so the source follows the call. */
unsigned __attribute__((noinline)) invoke()
{
    register unsigned r asm("r0");
    __asm__ volatile("svc #5" : "=r"(r) :: "memory");
    return r;
}

unsigned count;

static inline __attribute__((always_inline)) unsigned wrap(void)
{
    unsigned i = invoke();
    count = i;
    return i;
}

unsigned outer(void)
{
    return wrap();
}
