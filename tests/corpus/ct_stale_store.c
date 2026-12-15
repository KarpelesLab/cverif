/* The first check of store does not yet know that fill initializes tmp.
 * dst can alias flag. Only the second build can make flag secret. */
#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

unsigned *dst;
unsigned flag, table[2];

NI unsigned fill(unsigned key, unsigned *out)
{
#ifdef LEAK
    *out = key;
#else
    *out = 0;
#endif
    return key;
}

NI unsigned store(unsigned key)
{
    unsigned tmp;
    unsigned value = fill(key, &tmp);
    *dst = tmp;
    return value;
}

NI unsigned outer(unsigned key)
{
    unsigned value = store(key);
    return value ^ table[flag & 1];
}
