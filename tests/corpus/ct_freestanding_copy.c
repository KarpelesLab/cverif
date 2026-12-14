/* In a freestanding translation unit, the source call is opaque. The
 * linked routine still takes its length in the register the ABI names. */
typedef unsigned char byte;
typedef struct {
    unsigned count;
    byte data[64];
} Context;
extern void *memcpy(void *, const void *, unsigned);

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

volatile unsigned sink;

NI void append(Context *c, const byte *src)
{
    unsigned used = c->count & 63;
    memcpy(&c->data[used], src, 64 - used);
}

NI void finish(Context *c)
{
    if (c->count) sink = c->count;
}

void entry(Context *c, const byte *src)
{
    append(c, src);
    finish(c);
}

NI void overwrite(Context *c, const byte *src)
{
    memcpy(&c->count, src, sizeof(c->count));
}

NI void inspect(Context *c)
{
    if (c->count) sink = c->count;
}

void bad(Context *c, const byte *src)
{
    overwrite(c, src);
    inspect(c);
}
