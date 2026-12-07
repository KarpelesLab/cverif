/* An array cleared by its initialiser next to variable-length arrays cleared with memset
   (issue #87, trezor-crypto's shamir_interpolate): GCC clears the array with a call of
   memset as well. */
typedef unsigned int uint32_t;
typedef unsigned char uint8_t;
void *memset(void *, int, unsigned int);

void fill(uint32_t *r);

void one(uint8_t n) {
    uint32_t x[8] = {0};
    uint32_t xs[n][8];
    memset(xs, 0, sizeof(xs));
    fill(xs[0]);
    fill(x);
}

void two(uint8_t n) {
    uint32_t x[8] = {0};
    uint32_t xs[n][8];
    memset(xs, 0, sizeof(xs));
    uint32_t ys[n][8];
    memset(ys, 0, sizeof(ys));
    fill(xs[0]);
    fill(ys[0]);
    fill(x);
}
