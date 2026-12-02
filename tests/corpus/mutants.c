/* Each MUTANT value changes the behaviour of exactly one function.  The tests compile
 * with -DMUTANT=n and verify against the unmodified source: the difference must be found. */
#ifndef MUTANT
#define MUTANT 0
#endif

extern int ext_a(int);
extern int ext_b(int);

struct pair {
    int first, second;
};

const unsigned char m_table_data[4] = {
    10, 20,
#if MUTANT == 8
    31,
#else
    30,
#endif
    40};

int m_add(int a, int b) {
#if MUTANT == 1
    return a - b;
#else
    return a + b;
#endif
}

int m_cmp(int a, int b) {
#if MUTANT == 2
    return a <= b ? 1 : 2;
#else
    return a < b ? 1 : 2;
#endif
}

unsigned m_const(unsigned x) {
#if MUTANT == 3
    return x * 1000003u + 12346u;
#else
    return x * 1000003u + 12345u;
#endif
}

unsigned m_loop(unsigned x) {
    unsigned s = 0;
#if MUTANT == 4
    for (unsigned i = 0; i < 7; i++)
#else
    for (unsigned i = 0; i < 8; i++)
#endif
        s += x >> i;
    return s;
}

void m_store(struct pair *p, int v) {
#if MUTANT == 5
    p->first = v;
#else
    p->second = v;
#endif
}

int m_call(int x) {
#if MUTANT == 6
    return ext_a(x + 2);
#else
    return ext_a(x + 1);
#endif
}

/* A hidden trigger value. */
int m_backdoor(unsigned key, int v) {
#if MUTANT == 7
    if (key == 0x5ec2e7u)
        return 1;
#endif
    return v > 0 && (key & 1);
}

int m_table(unsigned i) { return m_table_data[i & 3]; }

int m_order(int x) {
#if MUTANT == 9
    int b = ext_b(x);
    int a = ext_a(x);
#else
    int a = ext_a(x);
    int b = ext_b(x);
#endif
    return a ^ b;
}

int m_shift(int x) {
#if MUTANT == 10
    return (int)((unsigned)x >> 3);
#else
    return x >> 3;
#endif
}
