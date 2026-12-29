/* Switches a compiler makes a table of (tests/raw_table.rs): each function is linked alone,
   as an ELF file and as a raw image of the same bytes, and the two are verified.

   `convert` is the function of issue #274: inputs 3, 5, 8 and 10 have no case, and their
   entries of the table hold the default's address, as four different words. */

unsigned convert(unsigned n) {
    switch (n) {
    case 0: return 80;
    case 1: return 101;
    case 2: return 37;
    case 4: return 890;
    case 6: return 67;
    case 7: return 3;
    case 9: return 16;
    case 11: return 91;
    default: return 0;
    }
}

/* Two tables in one function, each with entries that share the default. */
unsigned two(unsigned n, unsigned m) {
    unsigned r;
    switch (n) {
    case 0: r = 80; break;
    case 1: r = 101; break;
    case 2: r = 37; break;
    case 4: r = 890; break;
    case 6: r = 67; break;
    case 7: r = 3; break;
    default: r = 0; break;
    }
    switch (m) {
    case 1: r += 5; break;
    case 2: r ^= 77; break;
    case 3: r *= 3; break;
    case 5: r -= 9; break;
    case 8: r <<= 2; break;
    case 9: r |= 4096; break;
    default: break;
    }
    return r;
}

/* A table whose entries all differ. */
unsigned distinct(unsigned n) {
    switch (n) {
    case 0: return 80;
    case 1: return 101;
    case 2: return 37;
    case 3: return 890;
    case 4: return 67;
    case 5: return 3;
    case 6: return 16;
    case 7: return 91;
    default: return 0;
    }
}

extern volatile unsigned port;

/* Cases that are not a table of values: an optimising compiler keeps the jumps (a table of
   offsets, `tbb`). */
unsigned effects(unsigned n, unsigned x) {
    switch (n) {
    case 0: port = x; return 80;
    case 1: port = x + 1; return x * 3;
    case 2: return x ^ 37;
    case 4: port = 7; return x >> 3;
    case 6: return x + 67;
    case 7: port = x; port = n; return 3;
    case 9: return x & 16;
    case 11: return ~x;
    default: return 0;
    }
}

/* The index is even: the entries of the odd values are read by no input. */
unsigned evens(unsigned n, unsigned x) {
    switch ((n & 7) * 2) {
    case 0: port = x; return 80;
    case 2: port = x + 1; return x * 3;
    case 4: return x ^ 37;
    case 6: port = 7; return x >> 3;
    case 8: return x + 67;
    case 10: port = x; port = n; return 3;
    case 12: return x & 16;
    default: return 0;
    }
}

volatile unsigned port;
