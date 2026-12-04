/* The two loops of loops.c that GCC 13 unrolls with -funroll-loops into a body of eight
   iterations entered Duff-style (unroll-O2.s, unroll-O3.s are its output). */

unsigned l_countdown(unsigned n) {
    unsigned acc = 1;
    while (n--)
        acc = acc * 31 + n;
    return acc;
}

unsigned l_sum_bytes(const unsigned char *p, unsigned n) {
    unsigned s = 0;
    for (unsigned i = 0; i < n; i++)
        s += p[i];
    return s;
}
