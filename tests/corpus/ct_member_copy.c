/* A byte copy into part of Keccak's partial block (#74). */
typedef unsigned char byte;
typedef struct {
    unsigned long long hash[25];
    unsigned long long message[24];
    unsigned used;
    unsigned rate;
} Record;

#ifdef MOVE
#define transfer memmove
#else
#define transfer memcpy
#endif
extern void *transfer(void *, const void *, unsigned);

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

NI void append(Record *r, const byte *key, unsigned n)
{
#ifdef WHOLE
    /* This copy starts at the same address as message but is allowed
     * to reach all the way through used. */
    transfer((byte *)r + 200, key, n + 4);
#else
    if (r->used) transfer((byte *)r->message + r->used, key, n);
    else transfer(r->message, key, n);
#ifdef OVERWRITE
    r->used = *key;
#endif
#endif
}

NI byte finish(Record *r)
{
#ifdef INDEX
    return ((byte *)r->message)[((byte *)r->message)[0] & 127];
#else
    return ((byte *)r->message)[r->used & 127];
#endif
}

byte entry(const byte *key, unsigned idx, unsigned n)
{
    Record r = {0};
    if (idx > 192 || n > 192 - idx) return 0;
#ifdef SECRET_LENGTH
    if (idx > 128) return 0;
    n = *key & 63;
#endif
    r.used = idx;
    append(&r, key, n);
    return finish(&r);
}
