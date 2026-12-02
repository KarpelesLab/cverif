/* Loops whose trip count depends on the input: proved by induction, not by unrolling. */
#include <stdint.h>

extern int ext_step(int);
extern void ext_put(int);

#define STATUS (*(volatile uint32_t *)0x40001000)
#define DATA (*(volatile uint32_t *)0x40001004)

/* ---- scalar loops ---- */

unsigned l_sum_n(unsigned n) {
    unsigned s = 0;
    for (unsigned i = 0; i < n; i++)
        s += i ^ (s >> 3);
    return s;
}

unsigned l_gcd(unsigned a, unsigned b) {
    while (b) {
        unsigned t = a % b;
        a = b;
        b = t;
    }
    return a;
}

int l_popcount(unsigned x) {
    int n = 0;
    while (x) {
        n += x & 1;
        x >>= 1;
    }
    return n;
}

unsigned l_collatz(unsigned x) {
    unsigned steps = 0;
    while (x > 1) {
        if (x & 1)
            x = 3 * x + 1;
        else
            x >>= 1;
        steps++;
    }
    return steps;
}

unsigned l_do_while(unsigned x) {
    unsigned n = 0;
    do {
        n++;
        x /= 10;
    } while (x);
    return n;
}

unsigned l_countdown(unsigned n) {
    unsigned acc = 1;
    while (n--)
        acc = acc * 31 + n;
    return acc;
}

unsigned l_two_vars(unsigned a, unsigned b) {
    unsigned r = 0;
    while (a < b) {
        r ^= a * b;
        a += 3;
        b -= 1;
    }
    return r;
}

unsigned l_isqrt(unsigned x) {
    unsigned r = 0;
    while ((r + 1) * (r + 1) <= x && r < 65535)
        r++;
    return r;
}

/* ---- memory loops ---- */

unsigned l_strlen(const char *s) {
    unsigned n = 0;
    while (s[n])
        n++;
    return n;
}

unsigned l_strlen_ptr(const char *s) {
    const char *p = s;
    while (*p)
        p++;
    return (unsigned)(p - s);
}

unsigned l_sum_bytes(const unsigned char *p, unsigned n) {
    unsigned s = 0;
    for (unsigned i = 0; i < n; i++)
        s += p[i];
    return s;
}

int l_sum_ints(const int *p, int n) {
    int s = 0;
    for (int i = 0; i < n; i++)
        s ^= p[i];
    return s;
}

void l_fill(unsigned char *p, unsigned n, unsigned char v) {
    for (unsigned i = 0; i < n; i++)
        p[i] = v;
}

void l_copy(unsigned char *dst, const unsigned char *src, unsigned n) {
    while (n--)
        *dst++ = *src++;
}

int l_find(const unsigned char *p, unsigned n, unsigned char x) {
    for (unsigned i = 0; i < n; i++)
        if (p[i] == x)
            return (int)i;
    return -1;
}

int l_memcmp(const unsigned char *a, const unsigned char *b, unsigned n) {
    for (unsigned i = 0; i < n; i++)
        if (a[i] != b[i])
            return a[i] < b[i] ? -1 : 1;
    return 0;
}

uint8_t l_xor_sum(const uint8_t *p, unsigned n) {
    uint8_t c = 0;
    while (n--)
        c ^= *p++;
    return c;
}

/* A bitwise inner loop with a constant trip count inside a loop over the input. */
uint8_t l_crc8(const uint8_t *p, unsigned n) {
    uint8_t crc = 0;
    for (unsigned i = 0; i < n; i++) {
        crc ^= p[i];
        for (int k = 0; k < 8; k++)
            crc = (crc & 0x80) ? (uint8_t)((crc << 1) ^ 0x07) : (uint8_t)(crc << 1);
    }
    return crc;
}

void l_incr_all(uint16_t *p, unsigned n) {
    for (unsigned i = 0; i < n; i++)
        p[i]++;
}

/* ---- loops with observable events ---- */

int l_call_each(int n) {
    int s = 0;
    for (int i = 0; i < n; i++)
        s += ext_step(i);
    return s;
}

void l_put_string(const char *s) {
    while (*s)
        ext_put(*s++);
}

void l_wait_ready(void) {
    while (!(STATUS & 1))
        ;
}

void l_send(const uint8_t *p, unsigned n) {
    for (unsigned i = 0; i < n; i++) {
        while (!(STATUS & 2))
            ;
        DATA = p[i];
    }
}

/* ---- nested and consecutive loops ---- */

unsigned l_nested(unsigned n, unsigned m) {
    unsigned s = 0;
    for (unsigned i = 0; i < n; i++)
        for (unsigned j = 0; j < m; j++)
            s += i ^ j;
    return s;
}

unsigned l_twice(const unsigned char *p, unsigned n) {
    unsigned a = 0, b = 0;
    for (unsigned i = 0; i < n; i++)
        a += p[i];
    for (unsigned i = 0; i < n; i++)
        b ^= p[i];
    return a * 3 + b;
}
