/* Shifts by a computed amount, and masks of a sign-extended byte (as in the decoding of a
   bytecode prelude: `S |= (z & 0x30) << 2 * n`). */
unsigned sh(unsigned x, unsigned n) { return x << n; }
unsigned shr(unsigned x, unsigned n) { return x >> (n - 3); }
unsigned frame(const unsigned char *p, unsigned n) {
    unsigned b = p[0];
    return 4 * ((b & 0x30) << (2 * n)) + 12 * ((b & 2) << n) + 24;
}
int low(const signed char *p) { return *p & 0x7e; }
int sign(const signed char *p) { return *p & 0x180; }
/* controls */
unsigned sh_ok(unsigned x, unsigned n) { return x << n; }
unsigned frame_ok(const unsigned char *p, unsigned n) {
    unsigned b = p[0];
    return 4 * ((b & 0x30) << (2 * n)) + 12 * ((b & 2) << n) + 24;
}
int low_ok(const signed char *p) { return *p & 0x7e; }
