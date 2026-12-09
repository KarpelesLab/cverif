/* A function the source follows that the binary has as a piece of its own, with its own
 * canary check (GCC's `ctx_init.part.0`, the part past the test of a null context; the
 * whole `ctx_init` is not linked in): KeepKey's sha256_Raw calling sha256_Init (issue #120).
 * `wipe`, whose code is not under proof, may change the guard while the piece runs, and the
 * piece's check then calls __stack_chk_fail before the caller makes its next calls. */
#include <stddef.h>
#include <stdint.h>

uint32_t __stack_chk_guard;

void __attribute__((noreturn)) __stack_chk_fail(void)
{
    for (;;)
        ;
}

typedef struct {
    uint32_t state[8];
    uint64_t count;
    uint8_t buf[64];
} ctx_t;

extern void wipe(void *p, size_t n);
extern void ctx_update(ctx_t *c, const uint8_t *data);
extern void ctx_final(ctx_t *c, uint8_t *out);

static const uint32_t initial[8] = {1, 2, 3, 4, 5, 6, 7, 8};

void ctx_init(ctx_t *c)
{
    if (c == NULL)
        return;
    for (int i = 0; i < 8; i++)
        c->state[i] = initial[i];
    wipe(c->buf, sizeof c->buf);
    c->count = 0;
}

void ctx_raw(uint8_t *out)
{
    ctx_t c;
    ctx_init(&c);
    ctx_update(&c, out);
    ctx_final(&c, out);
}

/* The guard may also change before the piece runs. */
void ctx_raw_wiped(uint8_t *out)
{
    ctx_t c;
    wipe(out, 4);
    ctx_init(&c);
    ctx_update(&c, out);
    ctx_final(&c, out);
}

/* The piece is the last call, followed only by a store (issue #138): where its check
 * fails, the source has made every call. */
uint32_t g_inits;

void ctx_raw_last(void)
{
    ctx_t c;
    ctx_init(&c);
    g_inits += c.state[0];
}

/* After the piece returns, a path that does not return (issue #140: Trezor's storage_wipe
 * follows set_wipe_code, whose result `ensure` tests, calling __fatal_error where it
 * failed): where the piece's check fails, the source goes on into `fatal`. */
extern void __attribute__((noreturn)) fatal(void);

void ctx_raw_fatal(uint8_t *out)
{
    ctx_t c;
    ctx_init(&c);
    if (out[0] == 0)
        fatal();
    ctx_update(&c, out);
}
