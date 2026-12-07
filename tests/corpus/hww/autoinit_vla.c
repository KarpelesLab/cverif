/* Fixed-size locals left uninitialised next to a variable-length array, built with
   -ftrivial-auto-var-init= (issue #91, SPHINCS+'s SPX_thash): GCC fills each local with a
   call of memset where it is declared, then the array with another. */
typedef unsigned int uint32_t;
typedef unsigned char uint8_t;

void fin(uint8_t *out, const uint8_t *buf, unsigned n);
void fin2(uint8_t *out, uint32_t *st, const uint8_t *buf, unsigned n);

void one(unsigned n) {
    uint8_t out[32];
    uint8_t buf[n];
    fin(out, buf, n);
}

void two(unsigned n) {
    uint8_t outbuf[32];
    uint32_t state[10];
    uint8_t buf[n];
    fin2(outbuf, state, buf, n);
}

/* A local given a value after its fill. */
void given(unsigned n, uint8_t v) {
    uint8_t out[32];
    out[5] = v;
    uint8_t buf[n];
    fin(out, buf, n);
}
