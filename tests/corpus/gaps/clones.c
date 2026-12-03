/* Functions GCC keeps only as clones with another interface than the source's. */
typedef unsigned int u32;

u32 ext(u32);

/* `tag` is not used: the clone (.isra) is not handed it. */
static __attribute__((noinline)) u32 walk(const u32 *v, u32 n, u32 tag) {
    u32 s = ext(v[0]);
    (void)tag;
#if MUTANT == 1
    s += ext(v[n] + 1);
#else
    s += ext(v[n]);
#endif
    return s;
}

/* `mode` is 3 at every call: the clone (.constprop) has it built in. */
static __attribute__((noinline)) u32 scale(u32 x, u32 mode, u32 y) {
    if (mode & 1)
        x = ext(x);
#if MUTANT == 2
    if (mode & 4)
#else
    if (mode & 2)
#endif
        x += ext(y);
    return x * mode;
}

u32 use_a(const u32 *v, u32 n) { return walk(v, n, 1) + scale(n, 3, v[0]); }
u32 use_b(const u32 *v, u32 n) { return walk(v + 1, n, 2) ^ scale(v[1], 3, n); }

/* A function only reached through a pointer the compiler sees through: it has no code of
   its own in the binary, and the call through the pointer is the function. */
static u32 twice(u32 x) {
#if MUTANT == 3
    return ext(x) * 3;
#else
    return ext(x) * 2;
#endif
}
static inline __attribute__((always_inline)) u32 apply(u32 (*f)(u32), u32 x) { return f(x) + 1; }
u32 through(u32 x) { return apply(twice, x); }
