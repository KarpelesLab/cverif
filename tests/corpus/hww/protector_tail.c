/* The stack protector's check before a sibling call that ends the function (issue #138):
 * GCC compares the canary, calls __stack_chk_fail if the guard changed, then releases the
 * frame and branches to the last callee (`b memset`, `bx r3`).  The callees have no source
 * here: they may change the guard. */
#include <stddef.h>
#include <stdint.h>
#include <string.h>

uint32_t __stack_chk_guard;

void __attribute__((noreturn)) __stack_chk_fail(void)
{
    for (;;)
        ;
}

typedef struct {
    uint32_t initialized;
    uint32_t bus;
    uint8_t pad[16];
} drv_t;

drv_t g_drv;
void (*g_done)(uint32_t);

extern void poll(uint32_t *p);
extern void bus_close(uint32_t bus);
extern void power_down(void);
extern void fill(uint8_t *buf, size_t n);
extern void report(uint32_t v);

/* The Trezor kernel's touch_deinit: the check, then `b memset`. */
void dev_deinit(void)
{
    drv_t *d = &g_drv;
    uint32_t local;
    poll(&local);
    bus_close(d->bus);
    if (d->initialized == 0xAAAAAAAAU)
        power_down();
    memset(d, 0, sizeof(drv_t));
}

/* A local array no callee is given, then a call through a pointer (Trezor's ui_progress:
 * `bx r3`). */
void notify(uint32_t *p, uint32_t i)
{
    uint8_t buf[8];
    poll(p);
    memcpy(buf, p, sizeof buf);
    g_done(buf[i & 7]);
}

/* A local array a callee is given, then a call of a function compared as a call: not a
 * sibling call (the callee may read the array through a pointer `fill` kept). */
void forward(uint32_t v)
{
    uint8_t buf[8];
    fill(buf, sizeof buf);
    g_drv.initialized = v;
    report(buf[3]);
}

/* Not a sibling call: the source writes after its last call. */
void dev_reset(void)
{
    uint32_t local;
    poll(&local);
    memset(&g_drv, 0, sizeof(drv_t));
    g_drv.bus = local;
}
