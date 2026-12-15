/* One caller sets a pointer from a secret. The other passes a secret
 * buffer, with no such store. Both use the same getter (#74). */
typedef struct { unsigned n; } State;
static State *current;
static State choices[2];

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

NI void install(State *s) { current = s; }

NI State *get(unsigned *saved, unsigned *out)
{
    *out = *saved;
#ifdef OTHER_RETURN
    if (*saved & 1) return &choices[0];
#endif
    return current;
}

NI unsigned read_first(const State *s) { return s->n; }
NI unsigned read_second(const State *s) { return s->n + 1; }

unsigned first(unsigned key)
{
    unsigned copy;
    State *p = get(&key, &copy);
    return read_first(p) ^ copy;
}

unsigned second(unsigned key)
{
    install(choices + (key & 1));
    unsigned copy;
    State *p = get(&key, &copy);
    return read_second(p) ^ copy;
}
