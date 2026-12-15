/* The verifier sees the declaration and the linked Thumb implementation,
 * with no timing contract. Its possible stores still affect other checks. */
typedef struct {
    unsigned value;
    unsigned count;
} Record;

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

extern void leaf(Record *out, const unsigned *in);
#ifndef __CVERIF__
__asm__(".text\n.thumb\n.thumb_func\n.global leaf\n.type leaf, %function\n"
        "leaf:\n"
        "ldr r2, [r1]\n"
#ifdef WRONG
        "str r2, [r0, #4]\n"
#elif defined(OTHER)
        "str r2, [r1]\n"
#elif defined(OUTSIDE)
        "str r2, [r0, #8]\n"
#else
        "str r2, [r0]\n"
#endif
        "bx lr\n.size leaf, .-leaf\n");
#endif

NI void process(Record *out, unsigned secret)
{
    leaf(out, &secret);
}

unsigned observed[8];

NI void consume(unsigned n)
{
    observed[n & 7] = 1;
}

void entry(Record *out, unsigned secret)
{
    out->count = 2;
    process(out, secret);
    consume(out->count);
}

/* Even when the leaf writes only to its caller's own frame, the
 * snapshot after the call must keep earlier world secrets. */
void local(Record *out, unsigned secret)
{
    Record tmp = {0, 0};
    out->value = secret;
#ifdef EARLIER
    out->count = secret;
#else
    out->count = 2;
#endif
    leaf(&tmp, &secret);
    consume(out->count);
}
