/* A pointer walks backwards over a local buffer inside an inlined loop. */

extern int send_digits(const char *, unsigned);

static int emit_number(unsigned x, unsigned base) {
    char digits[16];
    char *end = digits + sizeof(digits);
    char *p = end;
    if (!x) {
        *--p = '0';
    } else {
        do {
            unsigned c = x % base;
            x /= base;
#ifdef MUTANT
            *--p = c < 10 ? '1' + c : 'a' - 10 + c;
#else
            *--p = c < 10 ? '0' + c : 'a' - 10 + c;
#endif
        } while (p > digits && x);
    }
    return send_digits(p, end - p);
}

int print_decimal(unsigned n, unsigned times) {
    int total = 0;
    for (unsigned i = 0; i < times; i++) {
        total += emit_number(n + i, 10);
    }
    return total;
}
