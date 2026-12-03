/* The same unreadable helper as in specialise.c, but called: what it does with the unit's
 * internal functions is unknown, so none of them is verified for its callers' arguments
 * only. */

#define NOINLINE __attribute__((noinline))

extern int sink(int value, int mode);
extern void keep(void *p);

NOINLINE static int emit(int n, const int *a, unsigned char flags) {
    return sink(a[n] + (flags & 1), (flags & 4) ? 1 : 2);
}

static inline void *unreadable(int n) {
    (void)n;
    return __builtin_return_address(0);
}

void use_it(int n) {
    keep(unreadable(n));
}

int emit_w(int n, const int *a) {
    return emit(n, a, 4);
}

int emit_r(int n, const int *a) {
    return emit(n, a, 1);
}
