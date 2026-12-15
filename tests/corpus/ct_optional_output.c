/* A scalar conversion reports overflow through an optional out parameter.
 * An opaque observer after a call with NULL cannot read a secret written
 * through that parameter (#74). Calls sharing the same helper can still
 * pass an output, or a second pointer that does receive a secret. */
#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

extern void observe(void);

NI unsigned convert(unsigned secret, unsigned *overflow)
{
    if (overflow) *overflow = secret >> 7;
    return secret & 127;
}

unsigned discard(unsigned secret)
{
    unsigned value = convert(secret, 0);
    observe();
    return value;
}

unsigned keep(unsigned secret, unsigned *overflow)
{
    unsigned value = convert(secret, overflow);
    observe();
    return value;
}

NI unsigned split(unsigned secret, unsigned *overflow, unsigned *other)
{
    if (overflow) *overflow = secret >> 7;
    *other = secret;
    return secret & 127;
}

unsigned second(unsigned secret, unsigned *out)
{
    unsigned value = split(secret, 0, out);
    observe();
    return value;
}
