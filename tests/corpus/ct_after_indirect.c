/* A retry after a call through an unknown function pointer can see
 * different memory. The first call and other users still pass a
 * public pointer. A genuine leak on a later call must be reported. */
typedef struct { unsigned value; } State;
static State *current;
State options[2];

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

NI void install(State *s) { current = s; }
NI State *get(unsigned *a, unsigned *b) { *b = *a; return current; }
NI unsigned consume(State *s, unsigned x) { return s->value ^ x; }
volatile unsigned table[2];
NI unsigned later(unsigned x) { return table[x & 1]; }

unsigned one(unsigned key)
{
    unsigned copy;
    State *s = get(&key, &copy);
    return consume(s, copy);
}

unsigned retry(unsigned key, int (*callback)(unsigned *))
{
    unsigned copy, result = 0;
    do {
        State *s = get(&key, &copy);
#ifdef DIRECT
        s = options + (key & 1);
#endif
        result ^= consume(s, copy);
        if (!callback(&key)) break;
        result ^= later(key);
    } while (result);
    return result;
}
