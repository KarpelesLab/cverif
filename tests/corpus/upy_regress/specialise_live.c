/* The same unreadable helper as in specialise.c, but called.  What it does with the
 * internal functions it names is unknown, so those are not verified for their callers'
 * arguments only (`emit`, which it calls with any flags).  One it does not name it cannot
 * reach, and that one still is (`tally`). */

#define NOINLINE __attribute__((noinline))

extern int sink(int value, int mode);
extern void keep(void *p);

NOINLINE static int emit(int n, const int *a, unsigned char flags) {
    return sink(a[n] + (flags & 1), (flags & 4) ? 1 : 2);
}

NOINLINE static int tally(int n, const int *a, unsigned char flags) {
    return sink(a[n] - (flags & 1), (flags & 4) ? 3 : 4);
}

static inline void *unreadable(int n, const int *a) {
    sink(emit(n, a, (unsigned char)n), 0);
    return __builtin_frame_address(0);
}

void use_it(int n, const int *a) {
    keep(unreadable(n, a));
}

int emit_w(int n, const int *a) {
    return emit(n, a, 4);
}

int emit_r(int n, const int *a) {
    return emit(n, a, 1);
}

int tally_w(int n, const int *a) {
    return tally(n, a, 4);
}

int tally_r(int n, const int *a) {
    return tally(n, a, 1);
}
