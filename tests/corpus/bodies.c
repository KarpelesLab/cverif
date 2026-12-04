/* Function bodies that cverif proves only with more than a plain path-by-path comparison
 * (tests/bodies.rs): tail calls of a `void` function that the compiler turns into a loop
 * around the function's own loops, double-word comparisons and negations done in halves,
 * and calls through pointers that may be recursion.  Built with -DMUTANT=n, the function
 * named in the test differs from the source as built with MUTANT=0. */
#include <limits.h>
#include <stdbool.h>

#ifndef MUTANT
#define MUTANT 0
#endif

struct bnode {
    unsigned kind_n; /* kind in the low byte, number of children above */
    struct bnode *kids[];
};

int b_is_leaf(struct bnode *p);
void b_emit(int op, int arg);
int b_label(void);

/* Tail calls of a `void` function to itself, which compilers turn into a jump back to the
 * start (one with a negated parameter), next to two loops over the children. */
void b_cond(struct bnode *p, bool jump_if, int label) {
    if (b_is_leaf(p)) {
        if (jump_if == false)
            b_emit(1, label);
        return;
    }
    int n = p->kind_n >> 8;
    if ((p->kind_n & 0xff) == 1) {
        if (jump_if == false) {
        either:;
            int other = b_label();
            for (int i = 0; i < n - 1; i++)
                b_cond(p->kids[i], !jump_if, other);
            b_cond(p->kids[n - 1], jump_if, label);
            b_emit(2, other);
        } else {
        all:
#if MUTANT == 3
            for (int i = 0; i < n - 1; i++)
#else
            for (int i = 0; i < n; i++)
#endif
                b_cond(p->kids[i], jump_if, label);
        }
        return;
    } else if ((p->kind_n & 0xff) == 2) {
        if (jump_if == false)
            goto all;
        else
            goto either;
    } else if ((p->kind_n & 0xff) == 3) {
#if MUTANT == 1
        b_cond(p->kids[0], jump_if, label);
#elif MUTANT == 2
        b_cond(p->kids[1], !jump_if, label);
#else
        b_cond(p->kids[0], !jump_if, label);
#endif
        return;
    }
    b_emit(3 + jump_if, label);
}

/* Double-word comparisons, made with SUBS on the low words and SBCS on the high words. */
bool b_lt(long long x, long long y) {
#if MUTANT == 4
    return x <= y;
#else
    return x < y;
#endif
}

bool b_ge(unsigned long long x, unsigned long long y) {
#if MUTANT == 5
    return (long long)x >= (long long)y;
#else
    return x >= y;
#endif
}

long long b_neg_div(long long x) {
#if MUTANT == 6
    return x < 0 ? LLONG_MAX / x : 1;
#else
    return x < 0 ? LLONG_MIN / x : 1;
#endif
}

/* A call through a pointer in a function the binary has inline: the pointer may be the
 * address of that very function (recursion), which the binary calls like any other. */
struct btype {
    int flags;
    int (*call)(void *self, int n, int k);
};
const struct btype *b_type_of(void *o);
void b_raise(int code);

int b_call_n(void *fun, int n, int k) {
    const struct btype *t = b_type_of(fun);
    if (t->call != 0) {
#if MUTANT == 7
        return t->call(fun, k, n);
#else
        return t->call(fun, n, k);
#endif
    }
    b_raise(t->flags);
    return 0;
}

int b_call_0(void *fun) {
    return b_call_n(fun, 0, 0);
}

int b_call_1(void *fun, int k) {
#if MUTANT == 8
    return b_call_n(fun, 1, k + 1);
#else
    return b_call_n(fun, 1, k);
#endif
}
