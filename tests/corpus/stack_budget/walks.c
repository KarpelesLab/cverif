/* Functions whose verification goes deep on the stack of its thread, each in the way of
   one of the walks that look at it (issue #273): with a stack too small for a function,
   that function is given up and the others are verified.  `first` and `last` need next
   to nothing.  MUTANT changes what every function of the binary computes. */

#ifdef MUTANT
#define DIFFERS 1u
#else
#define DIFFERS 0u
#endif

unsigned first(unsigned x) { return x + 1u + DIFFERS; }

/* Calls of the source followed one inside the other. */
unsigned down(unsigned n) { return n ? down(n - 1u) + 1u : DIFFERS; }
unsigned from(unsigned x) { return down(40u) + x + DIFFERS; }

/* An expression nested 256 times. */
#define P(e) ((e) + 3u)
#define P4(e) P(P(P(P(e))))
#define P16(e) P4(P4(P4(P4(e))))
#define P64(e) P16(P16(P16(P16(e))))
#define P256(e) P64(P64(P64(P64(e))))
unsigned nested(unsigned x) { return P256(x) - 768u + DIFFERS; }

/* A `switch` of 48 cases far apart, whose arms join again. */
#define C(k) case (k) * 0x01000193u + 7u: r += (k) * 3u + 1u; break;
#define C4(k) C(k) C((k) + 1u) C((k) + 2u) C((k) + 3u)
#define C16(k) C4(k) C4((k) + 4u) C4((k) + 8u) C4((k) + 12u)
unsigned cases(unsigned x, unsigned y) {
    unsigned r = y;
    switch (x) {
    C16(1u) C16(17u) C16(33u)
    default: r ^= DIFFERS; break;
    }
    return r;
}

/* 96 tests in a row, each a branch of the machine code to the same place. */
#define A(i) p[i] &&
#define A4(i) A(i) A((i) + 1) A((i) + 2) A((i) + 3)
#define A16(i) A4(i) A4((i) + 4) A4((i) + 8) A4((i) + 12)
unsigned all(const unsigned char *p) {
    return (A16(0) A16(16) A16(32) A16(48) A16(64) A16(80) 1) ^ DIFFERS;
}

/* A value computed by 512 rounds, each from the last, then two branches that join again:
   a value some thousands of operations deep, gone through at the joins and, where the
   binary differs, on the inputs that show it. */
#define R(i) x = (x << 5 | x >> 27) + (y ^ (0x9e3779b9u * (i))); y = (y >> 3 | y << 29) ^ (x & (0x85ebca6bu + (i)));
#define R4(i) R(i) R((i) + 1u) R((i) + 2u) R((i) + 3u)
#define R16(i) R4(i) R4((i) + 4u) R4((i) + 8u) R4((i) + 12u)
#define R64(i) R16(i) R16((i) + 16u) R16((i) + 32u) R16((i) + 48u)
#define R256(i) R64(i) R64((i) + 64u) R64((i) + 128u) R64((i) + 192u)
unsigned rounds(unsigned x, unsigned y) {
    R256(1u) R256(257u)
    if (x & 1u) {
        y += 3u;
    }
    if (y & 4u) {
        x ^= 0x55u;
    }
    return (x ^ y) + DIFFERS;
}

unsigned last(unsigned x) { return x - 1u - DIFFERS; }
