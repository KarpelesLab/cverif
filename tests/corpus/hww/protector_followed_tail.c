/* The stack protector's check before a sibling call that ends a function the caller's
 * source follows (Trezor's `random_delays_init`, followed inside the bootloader's `main`
 * because its definition has no prototype: `void random_delays_init()`).  GCC compares the
 * canary, calls __stack_chk_fail if the guard changed, then releases the frame and branches
 * to the last callee (`b start_timer`).  The callees declared `extern` have no source here:
 * they may change the guard. */
#include <stddef.h>
#include <stdint.h>

uint32_t __stack_chk_guard;

void __attribute__((noreturn)) __stack_chk_fail(void)
{
    for (;;)
        ;
}

extern uint8_t rng(void);
extern void mix(uint32_t v);
extern uint32_t make_timer(uint32_t period);
extern void start_timer(uint32_t timer, uint32_t on);
extern void after(uint32_t v);
extern void __attribute__((noreturn)) halt(uint32_t code);

uint32_t g_state;

/* Given the caller's buffer, and keeping no pointer to it. */
void __attribute__((noinline)) fill(uint8_t *buf)
{
    buf[0] = rng();
    buf[1] = rng();
}

void __attribute__((noinline)) seed(const uint8_t *buf)
{
    mix((uint32_t)buf[0] << 8 | buf[1]);
}

/* No prototype: callers follow it instead of comparing its call. */
void delays_init()
{
    uint8_t buf[16];
    fill(buf);
    seed(buf);
    uint32_t t = make_timer(5);
    g_state = t;
    start_timer(t, 1);
}

/* The caller returns after more calls. */
void boot(uint32_t v)
{
    delays_init();
    after(v);
}

/* The caller does not return. */
void __attribute__((noreturn)) boot_halt(uint32_t v)
{
    delays_init();
    after(v);
    halt(v);
}

/* A loop cut in the caller is after the entire call of delays_init.
 * Its sibling call can still be preceded by a canary check (#138). */
void __attribute__((noreturn)) boot_loop(uint32_t v)
{
    delays_init();
    do {
        after(v);
    } while (--v);
    halt(0);
}
