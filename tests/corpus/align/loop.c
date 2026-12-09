/* Loops that read members of a structure at every iteration, as MicroPython's mp_vprintf
   calls print->print_strn(print->data, ...) (see tests/align.rs). */
typedef struct {
    void *data;
    void (*out)(void *data, int c);
} Out;

typedef struct __attribute__((packed)) {
    void *data;
    void (*out)(void *data, int c);
} POut;

/* The members of an ordinary structure: aligned wherever the source reads them. */
int out_each(const Out *o, const char *s) {
    int n = 0;
    for (; *s; s++) {
        o->out(o->data, *s);
        n++;
    }
    return n;
}

/* The same loop over a packed structure: the source promises no alignment. */
int pout_each(const POut *o, const char *s) {
    int n = 0;
    for (; *s; s++) {
        o->out(o->data, *s);
        n++;
    }
    return n;
}
