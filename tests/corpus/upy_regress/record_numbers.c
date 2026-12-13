#ifndef CHANGE
#define CHANGE 0
#endif

extern void send(unsigned);

static inline __attribute__((always_inline))
const unsigned char *number(const unsigned char *p, const unsigned char *end, unsigned *v) {
    if (p < end && *p >= '0' && *p <= '9') {
        *v = 0;
        do {
            *v = *v * (10 + (CHANGE == 1)) + *p++ - '0';
        } while (p < end && *p >= '0' && *p <= '9');
    }
    return p;
}

void records(const unsigned char *p, const unsigned char *end, unsigned count) {
    while (count--) {
        unsigned tag = *p++;
        unsigned n = 0;
        if (tag == '#') {
            p = number(p, end, &n);
        }
        unsigned v = 0;
        if (p < end && *p == ':') {
            p = number(p + 1, end, &v);
        }
        send(n + tag + v + (CHANGE == 2));
    }
}
