/* Branches, switches and loops. */

int nested(int a, int b) {
    int r = 0;
    if (a > 0) {
        if (b > 0)
            r = 1;
        else
            r = 2;
    } else if (a < 0) {
        r = 3;
    }
    return r + (a == b);
}

int ternary_chain(int x) { return x < 10 ? 1 : x < 100 ? 2 : x < 1000 ? 3 : 4; }

int goto_cleanup(int x) {
    int r = 0;
    if (x < 0)
        goto out;
    r = x & 0xffff;
    if (r > 100)
        goto out;
    r += 1;
out:
    return r;
}

int classify(int x) {
    switch (x) {
    case 0:
        return 10;
    case 1:
        return 20;
    case 2:
        return 30;
    case 3:
        return 45;
    case 7:
        return 99;
    default:
        return -1;
    }
}

int dense_switch(unsigned x, int v) {
    switch (x) {
    case 0:
        v += 1;
        break;
    case 1:
        v -= 1;
        break;
    case 2:
        v ^= 0x55;
        break;
    case 3:
        v = ~v;
        break;
    case 4:
        v <<= 2;
        /* fall through */
    case 5:
        v |= 1;
        break;
    case 6:
        v &= 0xff;
        break;
    default:
        v = 0;
    }
    return v;
}

int sum_to_10(void) {
    int s = 0;
    for (int i = 0; i < 10; i++)
        s += i;
    return s;
}

unsigned sum_squares_8(unsigned x) {
    unsigned s = 0;
    for (unsigned i = 0; i < 8; i++)
        s += (x + i) * (x + i);
    return s;
}

int popcount8(unsigned char x) {
    int n = 0;
    while (x) {
        n += x & 1;
        x >>= 1;
    }
    return n;
}

int first_set(unsigned x) {
    for (int i = 0; i < 32; i++)
        if (x & (1u << i))
            return i;
    return -1;
}

int digits(unsigned x) {
    int n = 0;
    do {
        n++;
        x /= 10;
    } while (x);
    return n;
}

/* Loops with an input-dependent trip count: proved up to the exploration bound. */
unsigned sum_n(unsigned n) {
    unsigned s = 0;
    for (unsigned i = 0; i < n; i++)
        s += i;
    return s;
}

unsigned gcd(unsigned a, unsigned b) {
    while (b) {
        unsigned t = a % b;
        a = b;
        b = t;
    }
    return a;
}
