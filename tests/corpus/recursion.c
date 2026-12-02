/* Recursion, and loops in functions called by others: proved by induction. */
#include <stdint.h>

struct node {
    struct node *l, *r;
    int v;
};

/* A loop in a function the callers call rather than inline. */
__attribute__((noinline)) static unsigned r_count(const char *s) {
    unsigned n = 0;
    while (s[n])
        n++;
    return n;
}

unsigned r_use_count(const char *s) { return r_count(s) * 2 + 1; }

unsigned r_use_count_twice(const char *a, const char *b) { return r_count(a) + r_count(b); }

/* Tail recursion (compilers turn it into a loop). */
unsigned r_gcd(unsigned a, unsigned b) { return b ? r_gcd(b, a % b) : a; }

unsigned r_last_bit(unsigned x, unsigned n) { return x <= 1 ? n : r_last_bit(x >> 1, n + 1); }

/* Recursion with an accumulator the compiler introduces. */
unsigned r_fact(unsigned n) { return n ? n * r_fact(n - 1) : 1; }

unsigned r_sum_to(unsigned n) { return n ? n + r_sum_to(n - 1) : 0; }

/* Recursion that stays recursion. */
int r_depth(const struct node *n) {
    if (!n)
        return 0;
    int a = r_depth(n->l), b = r_depth(n->r);
    return 1 + (a > b ? a : b);
}

int r_count_nodes(const struct node *n) { return n ? 1 + r_count_nodes(n->l) + r_count_nodes(n->r) : 0; }
