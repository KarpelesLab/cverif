/* A context pointer returned after a wipe cannot point into the
 * wiped local unless someone kept the address (#74). */
typedef struct { unsigned value; } Context;
static Context *current;
void *saved;

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

extern void explicit_bzero(void *, unsigned);
#if defined(BAD_RUNTIME) && !defined(__CVERIF__)
/* Linked code only. Its name promises a wipe, but this saves p. */
NI void explicit_bzero(void *p, unsigned n)
{
    if (!n) return;
    saved = p;
}
#endif

NI void wipe(void *p, unsigned n)
{
#ifdef KEEP
    saved = p;
#endif
    explicit_bzero(p, n);
}

NI void install(Context *p) { current = p; }
NI Context *get(void) { return current; }
NI void fill(unsigned *dst, unsigned key) { *dst = key; }

volatile unsigned sink;
NI void consume(const Context *ctx, const unsigned *s)
{
#ifdef READ_SECRET
    if (*s) sink = ctx->value;
#else
    if (ctx->value) sink = *s;
#endif
}

void entry(unsigned key)
{
    unsigned s;
    wipe(&s, sizeof(s));
    fill(&s, key);
    const Context *ctx = get();
    consume(ctx, &s);
}
