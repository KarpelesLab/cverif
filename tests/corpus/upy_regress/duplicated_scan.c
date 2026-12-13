extern const unsigned char *get(unsigned id, unsigned *len);
extern int active(unsigned id);

__attribute__((noinline)) const unsigned char *entry(unsigned id, unsigned *len) {
    return get(id, len);
}

// Keep both copies of the call after expanding the loop.
#ifdef EXPANDED
#pragma GCC optimize ("no-crossjumping")
#endif

static __attribute__((always_inline)) inline unsigned prefix(unsigned n, const unsigned char *key, unsigned limit) {
    unsigned id = 0;
    unsigned len;
    const unsigned char *s;
    while (id < n) {
        s = entry(id, &len);
#ifdef EXPANDED
got:
#endif
        if (!len || !active(id)) {
            ++id;
#ifdef EXPANDED
            if (id >= n) break;
            s = entry(id + (EXPANDED == 2), &len);
            goto got;
#else
            continue;
#endif
        }
        for (unsigned i = 0; i < len && i < limit; ++i) {
            if (s[i] != key[i]) {
#if EXPANDED == 3
                limit = i + 1;
#else
                limit = i;
#endif
                break;
            }
        }
        ++id;
    }
    return limit;
}

unsigned scan(unsigned n, const unsigned char *key, unsigned limit) {
    while (limit && !*key) {
        ++key;
        --limit;
    }
    return prefix(n, key, limit);
}
