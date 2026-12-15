/* A Keccak initializer clears the count through a separately marked
 * wipe. Only the outer caller knows how many bytes are cleared (#74). */
typedef struct {
    unsigned state[98];
    unsigned rest, rate;
} Context;

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

extern void explicit_bzero(void *, unsigned);

NI void wipe(void *p, unsigned n)
{
#ifdef SKIP
    if (n == 400) return;
#endif
#ifdef SHORT
    if (n < 8) return;
    n -= 8;
#endif
    explicit_bzero(p, n);
}

NI void init(Context *ctx)
{
#ifdef PARTIAL
    wipe(ctx, 395);
#else
    wipe(ctx, sizeof(*ctx));
#endif
    ctx->rate = 72;
}

volatile unsigned sink;

NI unsigned finish(Context *ctx)
{
    wipe((unsigned char *)ctx->state + (ctx->rest & 63), 1);
    if (ctx->rest) sink = 1;
    return ctx->rate;
}

unsigned entry(unsigned key)
{
    Context ctx;
    ctx.rest = key;
    init(&ctx);
#ifdef OVERWRITE
    ctx.rest = key;
#endif
    return finish(&ctx);
}
