/* An `optimize` attribute that names the stack protector.  GCC builds the function with
 * what the attribute names, whatever the unit's options; clang ignores the attribute. */
extern void fill(char *p, int n);

#if defined(NO_PROTECTOR)
#define OWN __attribute__((optimize("no-stack-protector")))
#elif defined(PROTECTOR)
#define OWN __attribute__((optimize("stack-protector-all")))
#else
#define OWN
#endif

OWN int buffer(int x)
{
    char buf[16];
    buf[0] = (char)x;
    fill(buf, 16);
#ifdef MUTANT
    return buf[2] + x;
#else
    return buf[1] + x;
#endif
}
