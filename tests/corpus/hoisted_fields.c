/* A shorter version of the loop in MicroPython's gc_info. Build the binary
   with HOIST to move both field loads ahead of the stores, as GCC does. */
struct input { unsigned limit; unsigned char *data; };
struct output { unsigned big, small; };

void count(struct output *out, const struct input *in, unsigned n) {
    if (n == 0) {
#if MUTANT == 1
        out->small = 0;
#endif
        return;
    }
#if HOIST
    unsigned limit = in->limit;
    unsigned char *data = in->data;
#endif
    out->big = 0;
    out->small = 0;
    for (unsigned i = 0; i < n; ++i) {
#if !HOIST
        unsigned limit = in->limit;
        unsigned char *data = in->data;
#endif
        unsigned value = data[i];
#if MUTANT == 2
        if (i == 0) ++value;
#elif MUTANT == 3
        if (i == 1) ++value;
#endif
        if (value > limit) ++out->big;
        else ++out->small;
#if MUTANT != 4
        if (value == 17) break;
#endif
    }
}
