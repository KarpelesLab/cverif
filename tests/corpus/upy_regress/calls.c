/* Calls to functions that are verified on their own.  Each MUTANT builds a binary that
 * differs from this source in what one caller hands to, or takes back from, a callee. */

struct pt {
    int x, y;
};

int shared;

__attribute__((noinline)) int mix(int a, int b) {
    return a * 3 - b;
}

__attribute__((noinline)) int mix2(int a, int b) {
    return a - b * 3;
}

__attribute__((noinline)) int sum_pt(struct pt p, int k) {
    return p.x + p.y * k;
}

__attribute__((noinline)) long long wide(int a, long long b, short c) {
    return b + a - c;
}

__attribute__((noinline)) int many(int a, int b, int c, int d, int e, int f) {
    return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f;
}

__attribute__((noinline)) int peek(const int *p) {
    return *p + 1;
}

__attribute__((noinline)) void bump(int *p) {
    *p += 1;
}

int use_mix(int a, int b) {
#if MUTANT == 1
    return mix(a, b + 1);
#elif MUTANT == 2
    return mix(b, a);
#elif MUTANT == 3
    return mix2(a, b);
#else
    return mix(a, b);
#endif
}

int use_store(int v) {
#if MUTANT == 4
    int r = peek(&shared);
    shared = v;
    return r;
#else
    shared = v;
    return peek(&shared);
#endif
}

int use_reload(int *p) {
    int before = *p;
    bump(p);
#if MUTANT == 5
    return before + before;
#else
    return before + *p;
#endif
}

int use_tail(int a, int b) {
#if MUTANT == 6
    return mix(a, b) + 1;
#else
    return mix(a, b);
#endif
}

int use_many(int a, int b) {
#if MUTANT == 7
    return many(a, b, 1, 2, 3, 5);
#else
    return many(a, b, 1, 2, 3, 4);
#endif
}

long long use_wide(int a, long long b) {
#if MUTANT == 8
    return wide(a, b + (1LL << 32), 7);
#else
    return wide(a, b, 7);
#endif
}

int use_pt(int a) {
    struct pt p = {a, 2};
#if MUTANT == 9
    p.y = 3;
#endif
    return sum_pt(p, a);
}

int use_narrow(int a) {
#if MUTANT == 10
    return (int)wide(1, 2, (short)(a + 1));
#else
    return (int)wide(1, 2, (short)a);
#endif
}

int use_twice(int a) {
#if MUTANT == 11
    return a;
#else
    bump(&shared);
    return a;
#endif
}
