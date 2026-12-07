/* Consecutive switches in code without loops (issue #62): each maps its value to one of a
   few constants, or changes a few variables, and the switches follow one another, so their
   ways through multiply (14^5 for `five`).  The compilers make a table of values of each
   (straight-line code), a jump table, a call of a switch helper (switches.S, as ARM
   Compiler 5 does), or a tree of comparisons (`sparse`).  MUTANT selects a wrong program
   (0: none). */

static unsigned map(unsigned x)
{
    unsigned v;
    switch (x & 15) {
    case 0: v = 3; break;
    case 1: v = 5; break;
    case 2: v = 7; break;
    case 3: v = 11; break;
    case 4: v = 13; break;
    case 5: v = 17; break;
    case 6: v = 19; break;
    case 7: v = 23; break;
    case 8: v = 29; break;
    case 9: v = 31; break;
    case 10: v = 37; break;
    case 11: v = 41; break;
    case 12: v = 43; break;
    default: v = 0; break;
    }
    return v;
}

#if MUTANT == 1
/* map with one entry of its table wrong */
static unsigned map_wrong(unsigned x)
{
    unsigned v;
    switch (x & 15) {
    case 0: v = 3; break;
    case 1: v = 5; break;
    case 2: v = 7; break;
    case 3: v = 11; break;
    case 4: v = 13; break;
    case 5: v = 17; break;
    case 6: v = 19; break;
    case 7: v = 24; break;
    case 8: v = 29; break;
    case 9: v = 31; break;
    case 10: v = 37; break;
    case 11: v = 41; break;
    case 12: v = 43; break;
    default: v = 0; break;
    }
    return v;
}
#define MAP3 map_wrong
#else
#define MAP3 map
#endif

unsigned five(unsigned a, unsigned b, unsigned c)
{
    unsigned s = map(a);
    s += map(b);
    s += MAP3(c);
    s += map(a);
    return s + map(b);
}

/* Cases that change two variables, fall into the next one, cover a range, or are left to
   no default. */
#if MUTANT == 2
#define NINE 8
#else
#define NINE 9
#endif

unsigned mix(unsigned x, unsigned y, unsigned z)
{
    unsigned a = 1, b = 2;
    switch (x & 7) {
    case 0: a += 5; /* fall through */
    case 1: b += 9; break;
    case 2: a = y; b = a + 1; break;
    case 4 ... 6: a ^= 3; break;
    }
    switch (y & 7) {
    case 0: a += 5; /* fall through */
    case 1: b += 9; break;
    case 2: a = z; b = a + 1; break;
    case 4 ... 6: a ^= 3; break;
    }
    switch (z & 7) {
    case 0: a += 5; /* fall through */
    case 1: b += 9; break;
    case 2: a = x; b = a + 1; break;
    case 4 ... 6: a ^= 3; break;
    }
    switch ((x ^ y) & 7) {
    case 0: a += 5; /* fall through */
    case 1: b += NINE; break;
    case 2: a = y; b = a + 1; break;
    case 4 ... 6: a ^= 3; break;
    }
    switch ((y ^ z) & 7) {
    case 0: a += 5; /* fall through */
    case 1: b += 9; break;
    case 2: a = z; b = a + 1; break;
    case 4 ... 6: a ^= 3; break;
    }
    return a * 3 + b;
}

/* Switches of a few sparse cases each (8^4 ways through), which the compilers make trees of
   comparisons of, the cases placed out of line (some before the tree, jumping back to where
   it ends), threaded into the next switch's tree or copied into it.  MUTANT 3 changes a value
   in one case of one switch; MUTANT 4 makes one case go on after the wrong switch. */
#define SPARSE(e, o, K, J) \
    switch (e) { \
    case 3: a += 5; /* fall through */ \
    case 17: b += 9; break; \
    case 40: a = (o); b = a + 1; J; \
    case 100: a ^= 3; break; \
    case 1000: b -= a; break; \
    case 5000: a = b + 7; break; \
    case 77777: b ^= K; a += 1; break; \
    default: a += 2; break; \
    }

#if MUTANT == 3
#define K3 0x54
#else
#define K3 0x55
#endif
#if MUTANT == 4
#define J2 goto skip
#else
#define J2 break
#endif

unsigned sparse(unsigned x, unsigned y, unsigned z)
{
    unsigned a = 1, b = 2;
    SPARSE(x, y, 0x55, break)
    SPARSE(y, z, 0x55, J2)
    SPARSE(z, x, K3, break)
skip:
    SPARSE(x ^ y, y, 0x55, break)
    return a ^ b;
}
