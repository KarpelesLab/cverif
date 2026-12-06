/* Shifts by a computed amount, and masks of a sign-extended byte: wrong versions. */
/* Only the low four bits of the amount: another value for n = 16..31. */
unsigned sh(unsigned x, unsigned n) { return x << (n & 15); }
/* Off by one. */
unsigned shr(unsigned x, unsigned n) { return x >> (n - 2); }
/* The second amount doubled. */
unsigned frame(const unsigned char *p, unsigned n) {
    unsigned b = p[0];
    return 4 * ((b & 0x30) << (2 * n)) + 12 * ((b & 2) << (2 * n)) + 24;
}
/* The zero-extended byte with bit 7 kept as well. */
int low(const signed char *p) { return *(const unsigned char *)p & 0xfe; }
/* The zero-extended byte where the mask keeps a copy of the sign. */
int sign(const signed char *p) { return *(const unsigned char *)p & 0x180; }
/* controls: the same with the other extension and a byte-wide amount */
unsigned sh_ok(unsigned x, unsigned n) { return x << (n & 0xff); }
unsigned frame_ok(const unsigned char *p, unsigned n) {
    int b = (signed char)p[0];
    return 4 * ((b & 0x30) << (unsigned char)(2 * n)) + 12 * ((b & 2) << (unsigned char)n) + 24;
}
int low_ok(const signed char *p) { return *(const unsigned char *)p & 0x7e; }
