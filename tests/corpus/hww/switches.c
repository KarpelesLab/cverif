/* Consecutive switches in code without loops (issue #62): each maps its value to one of a
   few constants, or changes a few variables, and the switches follow one another, so their
   ways through multiply (14^5 for `five`).  The compilers make a table of values of each
   (straight-line code), a jump table, or a call of a switch helper (switches.S, as ARM
   Compiler 5 does).  MUTANT selects a wrong program (0: none). */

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
