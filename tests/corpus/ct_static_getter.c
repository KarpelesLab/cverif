/* A getter accesses a context pointer even when its caller passes
 * memory holding a secret elsewhere (#74). */
typedef struct { unsigned value; } State;
static State *current;
static State choices[2];

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

NI void install(State *s)
{
    current = s;
}

NI void replace(State **slot, unsigned x)
{
    *slot = choices + (x & 1);
}

NI State *get(const State *arg, unsigned *saved)
{
    if (!arg) return 0;
    *saved = arg->value;
    return current;
}

NI unsigned consume(const State *s)
{
    return s->value;
}

extern void alter(unsigned value);

unsigned entry(unsigned secret)
{
#ifdef BRANCH
    /* The branch leaks bit one. The getter reads the same pointer on
     * its path unless a subsequent call or store leaks bit zero. */
    if (secret & 2) return consume(choices);
#endif
    State scratch = {secret};
#ifdef DIRECT
    current = choices + (secret & 1);
#elif defined(SETTER)
    install(choices + (secret & 1));
#elif defined(ALIAS)
    replace(&current, secret);
#elif defined(OPAQUE)
    alter(secret);
#endif
    unsigned saved;
    State *s = get(&scratch, &saved);
    return consume(s) ^ saved;
}

#ifdef MIXED
unsigned other(unsigned secret)
{
    State scratch = {secret};
    install(choices + (secret & 1));
    unsigned saved;
    State *s = get(&scratch, &saved);
    return consume(s) ^ saved;
}
#endif
