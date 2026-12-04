/* Orders of evaluation the language leaves open: the compilers choose, and differ. */
typedef unsigned char u8;
typedef unsigned long long u64;
extern u8 ext_b(u8);
extern u64 ext_u64(u64);
extern _Bool ext_bool(void);
extern int a(void);
extern int b(void);
struct S {
    int x;
    int y;
};
extern struct S *gp(void);
volatile u8 g_vol;
int arr[8];
signed char g_s8;
#define MMIO8 (*(volatile u8 *)0x40001000u)
#define MMIO32 (*(volatile unsigned *)0x40001004u)

void or_call(void) {
#if MUTANT == 1
    MMIO8 = ext_b(3);
#else
    MMIO8 |= ext_b(3);
#endif
}
void or_volatile(void) { MMIO8 |= g_vol; }
void or_wide(void) { MMIO32 |= MMIO8; }
void index_call(void) { arr[a() & 7] = b(); }
void member_call(void) { gp()->x = a(); }
u64 divide(void) { return ext_u64(5) / (u64)(ext_bool() | 1); }
int overflow(void) {
    signed char r;
    if (__builtin_mul_overflow(ext_b(3), g_s8, &r))
        return -1;
    return r;
}
int difference(void) { return a() - b(); }
/* What is sequenced stays in its order. */
int sequenced(void) {
#if MUTANT == 2
    int y = b();
    int x = a();
#else
    int x = a();
    int y = b();
#endif
    return x - y;
}
int both(void) {
#if MUTANT == 3
    return b() && a();
#else
    return a() && b();
#endif
}
int comma(void) {
#if MUTANT == 4
    return (b(), a());
#else
    return (a(), b());
#endif
}
/* A value stored through a pointer read from memory, where the call computing the value may
   change that pointer: the language leaves open whether the pointer is read before or after
   the call, and that choice is made at each evaluation (here once per path, then once per
   iteration of a loop proved by induction, together with another such store that the
   compiler may order the other way).  5 and 6: the value is stored one place further on. */
struct T {
    int *p;
    int *q;
};
extern int get(struct T *);
void store_call(struct T *t) {
#if MUTANT == 5
    t->p[1] = get(t);
#else
    *t->p = get(t);
#endif
}
void store_calls(struct T *t, int n) {
    for (int i = 0; i < n; i++) {
        *t->q = a();
#if MUTANT == 6
        t->p[1] = get(t);
#else
        *t->p = get(t);
#endif
    }
}
