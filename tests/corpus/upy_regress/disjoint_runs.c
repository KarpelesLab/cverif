/* Copy two runs around a marker. Fetch a streamed input in the opposite
   order from an indexed input. */
extern unsigned next(void);
extern unsigned get_data(const unsigned **);
extern void put(unsigned);
extern unsigned marker(unsigned);

void copy_runs(unsigned *out, unsigned sizes, int streamed) {
    unsigned a = sizes & 255;
    unsigned b = (sizes >> 8) & 255;
    if (!streamed) {
        const unsigned *p;
        unsigned n = get_data(&p);
        if (n < a + b)
            return;
        for (unsigned i = 0; i < a; ++i)
            out[i] = p[n - 1 - i];
#if MUTANT
        out[a] = marker(n - a - b + 1);
#else
        out[a] = marker(n - a - b);
#endif
        for (unsigned i = 0; i < b; ++i)
            out[a + 1 + i] = p[b - 1 - i];
    } else {
        for (unsigned i = 0; i < b; ++i)
            out[a + b - i] = next();
        unsigned v;
        while ((v = next()))
            put(v);
        out[a] = marker(b);
        for (unsigned i = 0; i < a; ++i)
            out[a - i - 1] = next();
    }
}
