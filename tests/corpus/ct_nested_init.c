/* Both the wrapper and its caller are marked, as in #74. The wrapper
 * cannot assume a non-null argument. Its caller passes a local object. */
typedef unsigned char byte;
#ifdef WIDE_CONTEXT
/* Keccak's counters are after a 200-byte state and a 192-byte
 * partial block. Keep the wrapper within 512 bytes. */
typedef struct { unsigned state[98]; unsigned long long count; unsigned data[16]; } Record;
typedef struct { byte pad[8]; Record rec; } Box;
#else
typedef struct { unsigned state[8]; unsigned long long count; unsigned data[16]; } Record;
typedef struct { byte pad[64]; Record rec; } Box;
#endif

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

NI void wipe(void *p, unsigned len)
{
    while (len != 0) ((volatile byte *)p)[--len] = 0;
}

NI void init(Record *r)
{
    if (!r) return;
    wipe(r->data, 64);
    r->count = 0;
}

NI void update(Record *r, const byte *p, unsigned n)
{
    if (!n) return;
    if (r->count & 63) r->data[(r->count & 63) >> 2] = *p;
    r->state[0] = *p;
    r->count += n;
}

NI void finish(Record *r, byte *out)
{
    unsigned used = r->count & 63;
    wipe((byte *)r->data + used, 64 - used);
    out[0] = r->state[0];
}

#ifdef OVERWRITE_COUNT
NI void clobber(Record *r, const byte *key)
{
    ((byte *)&r->count)[0] = *key;
}
#endif

NI void start(Box *b, const byte *key)
{
    b->pad[0] = *key;
    init(&b->rec);
#ifdef SECRET_COUNT
    b->rec.count = *key;
#endif
    update(&b->rec, key, 64);
#ifdef OVERWRITE_COUNT
    clobber(&b->rec, key);
#endif
}

NI void end(Box *b, byte *out)
{
    finish(&b->rec, out);
    init(&b->rec);
    update(&b->rec, b->pad, 64);
    finish(&b->rec, out);
}

void entry(const byte *key, const byte *p, unsigned n, byte *out)
{
    Box b;
    start(&b, key);
    update(&b.rec, p, n);
    end(&b, out);
}
