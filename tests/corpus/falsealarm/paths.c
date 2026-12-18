/* Members of one structure type, and built-ins. */
typedef unsigned char u8;
typedef unsigned short u16;
typedef unsigned int u32;
typedef unsigned long long u64;
typedef long long s64;
struct __attribute__((packed)) pks {
    u8 a;
    u32 b;
    u8 v;
    u16 c;
};
struct pks g_pks;
enum small { S_A, S_B, S_C };
enum small g_e;
long long llabs(long long);

void members(struct pks *p) {
    g_pks.b = p->v;
#if MUTANT == 1
    g_pks.c = p->a;
#else
    g_pks.c = p->v;
#endif
}
void later_member(struct pks *p) {
    g_pks.v = p->b;
    g_pks.c = p->b;
}
int parity(void) {
#if MUTANT == 2
    return __builtin_popcount(g_e) >> 1 & 1;
#else
    return __builtin_parity(g_e);
#endif
}
int parity64(u64 x) { return __builtin_parityll(x); }
int first_set(s64 x) { return __builtin_ffsll(x); }
int sign_bits(int x) {
#if MUTANT == 3
    return __builtin_clrsb(x >> 1);
#else
    return __builtin_clrsb(x);
#endif
}
int sign_bits64(s64 x) { return __builtin_clrsbll(x); }
s64 magnitude(s64 x) { return llabs(x); }
int likely(int x) {
    if (__builtin_expect_with_probability(x > 3, 1, 0.9))
        return 7;
    return x;
}
int aligned(void *p) {
    int *q = __builtin_assume_aligned(p, 4);
    return *q;
}
int fetched(int *p) {
    __builtin_prefetch(p);
    return p[1];
}
int count16(u16 x) { return __builtin_popcountg(x); }
int trailing64(u64 x) { return __builtin_ctzg(x); }
int leading16(u16 x) { return __builtin_clzg(x); }
