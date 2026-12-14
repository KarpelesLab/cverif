/* The binary uses memcpy's result for the indexed store into dst. The
 * location of the exposed local cannot overlap this array (issue #152). */
typedef unsigned char byte;
extern void *memcpy(void *, const void *, unsigned);
extern void fill(byte *);
extern void observe(byte *, byte *);

#ifdef DATA
static byte dst[128] = {1};
#else
static byte dst[128];
#endif

void dispatch(const byte *a, unsigned n, byte tag)
{
    byte frame[32];
    if (n > 100)
        return;
    fill(frame);
#ifdef BINARY
    byte *p = memcpy(dst + 6, a, n);
    p[n] = tag;
#ifdef MUTANT
    /* Corrupt the local only when it lies just beyond dst. */
    if ((unsigned)frame - (unsigned)(dst + sizeof dst) < 16)
        frame[0] = 1;
#endif
#else
    memcpy(dst + 6, a, n);
    dst[6 + n] = tag;
#endif
    observe(frame, dst);
}

#ifdef BINARY
void __attribute__((noinline)) fill(byte *q)
{
    __asm__ volatile("" :: "r"(q) : "memory");
}

void __attribute__((noinline)) observe(byte *p, byte *q)
{
    __asm__ volatile("" :: "r"(p), "r"(q) : "memory");
}
void _start(void) { for (;;) ; }
#endif
