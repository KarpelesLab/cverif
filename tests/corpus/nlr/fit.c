/* An internal function whose callers only pass values of narrow unsigned types: the
   compiler knows the parameters are not negative and tests `n > 0` as `n != 0`. */
struct cfg {
    unsigned char nkw;
    unsigned short npos;
    signed char bias;
};
void emit(int *, int);

static __attribute__((noinline)) void setup(int *flags, int npos, int nkw) {
#if MUTANT == 1
    if (nkw > 1) {
#else
    if (nkw > 0) {
#endif
        flags[0] |= 8;
    }
#if MUTANT == 2
    if (npos > 3) {
#else
    if (npos > 0) {
#endif
        flags[0] |= 16;
    }
    flags[1] = npos;
    emit(flags, nkw);
}

void use_both(struct cfg *c, int *f) {
    setup(f, c->npos, c->nkw);
}

void use_const(struct cfg *c, int *f) {
    setup(f, 3, c->nkw);
}

/* The same shape with a caller that passes a signed value: nothing is known of `bias`. */
static __attribute__((noinline)) void lean(int *flags, int bias) {
#if MUTANT == 3
    if (bias != 0) {
#else
    if (bias > 0) {
#endif
        flags[0] |= 4;
    }
    emit(flags, bias);
}

void use_signed(struct cfg *c, int *f) {
    lean(f, c->bias);
}
