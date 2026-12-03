/* Functions with internal linkage that the compiler specialises for their callers.
 *
 * `emit` is only called with flags 0, 1, 2 or 3, so clang tests `flags >= 2` where the
 * source says `flags & 2`: the same for those values and no others.  cverif verifies such a
 * function for the values its callers pass, and its callers for passing them.
 *
 * MUTANT n makes the binary differ from the source built without it. */

#define NOINLINE __attribute__((noinline))

extern int sink(int value, int mode);

/* A helper nothing uses, of a kind the front end cannot read (the fortified <string.h> of
 * newlib has one in every unit of MicroPython): it cannot run, so it does not make the
 * unit's internal functions reachable in ways the source does not show. */
static inline void *never_used(int n) {
    (void)n;
    return __builtin_return_address(0);
}

NOINLINE static int emit(int n, const int *a, unsigned char flags) {
#if MUTANT == 1
    return sink(a[n] + (flags & 1), (flags & 1) ? 1 : 2);
#else
    return sink(a[n] + (flags & 1), (flags & 2) ? 1 : 2);
#endif
}

int emit_w(int n, const int *a) {
    return emit(n, a, 2);
}

int emit_w1(int n, const int *a) {
#if MUTANT == 2
    return emit(n, a, 2);
#else
    return emit(n, a, 2 | 1);
#endif
}

int emit_r(int n, const int *a) {
    return emit(n, a, 0);
}

int emit_r1(int n, const int *a) {
    return emit(n, a, 0 | 1);
}

/* The value reaches the function through another static function. */
NOINLINE static int scale(int x, unsigned shift) {
#if MUTANT == 3
    return sink(x, shift < 3 ? 8 >> shift : 0);
#else
    return sink(x, shift < 4 ? 8 >> shift : 0);
#endif
}

NOINLINE static int scale_twice(int x, unsigned shift) {
    return scale(x, shift) + scale(x + 1, shift);
}

int scale_a(int x) {
    return scale_twice(x, 1);
}

int scale_b(int x) {
    return scale_twice(x, 3);
}

/* Its address is taken: it can be called with anything, and is verified for anything. */
NOINLINE static int open_mode(int x, unsigned char flags) {
#if MUTANT == 4
    return sink(x, (flags >= 2) ? 1 : 2);
#else
    return sink(x, (flags & 2) ? 1 : 2);
#endif
}

int (*const mode_table[1])(int, unsigned char) = {open_mode};

int open_w(int x) {
    return open_mode(x, 2);
}

int open_r(int x) {
    return open_mode(x, 1);
}

/* One caller passes a value that is not a constant: verified for anything. */
NOINLINE static int any_mode(int x, unsigned char flags) {
#if MUTANT == 5
    return sink(x, (flags >= 2) ? 1 : 2);
#else
    return sink(x, (flags & 2) ? 1 : 2);
#endif
}

int any_w(int x) {
    return any_mode(x, 2);
}

int any_v(int x, unsigned char flags) {
    return any_mode(x, flags);
}

/* The caller changes its parameter before passing it on. */
NOINLINE static int bumped(int x, unsigned char flags) {
#if MUTANT == 6
    return sink(x, (flags >= 2) ? 1 : 2);
#else
    return sink(x, (flags & 2) ? 1 : 2);
#endif
}

NOINLINE static int bump(int x, unsigned char flags) {
    flags += x;
    return bumped(x, flags);
}

int bump_a(int x) {
    return bump(x, 1);
}

/* An argument the function never uses, and a result its callers never use: compilers
 * drop both from the generated code. */
NOINLINE static int unused_arg(int unused, int x) {
    (void)unused;
#if MUTANT == 7
    return sink(x, 8);
#else
    return sink(x, 7);
#endif
}

int drop_arg(int a, int b) {
    return unused_arg(a * 3 + 1, b);
}

NOINLINE static int always_five(int x) {
    sink(x, 9);
#if MUTANT == 8
    return 6;
#else
    return 5;
#endif
}

int const_result(int x) {
    return always_five(x) + x;
}

/* A pointer with internal linkage that is never written: the compiler uses the literal it
 * points to directly, and the pointer is not in the binary at all. */
static const char *words = "alph\341bet\341gamm\341";

const char *nth_word(unsigned n) {
    const char *c = words;
    while (n--) {
        while ((*c++ & 0x80) == 0) {
        }
    }
    return c;
}

char first_of(unsigned n) {
#if MUTANT == 9
    return nth_word(n)[1];
#else
    return nth_word(n)[0];
#endif
}

/* A result that no caller uses: clang does not compute it. */
NOINLINE static int note(int x, int *count) {
#if MUTANT == 10
    sink(x, 12);
#else
    sink(x, 11);
#endif
    if (x < 0) {
        return 0;
    }
    *count += 1;
    return 1;
}

void note_both(int a, int b, int *count) {
    note(a, count);
    (void)note(b, count);
}

/* Called with 1 and -1: a direction, which the compiler may take to be one or the other. */
NOINLINE static int pick(const int *a, int n, int dir) {
#if MUTANT == 11
    return sink(dir > 1 ? a[0] : a[n - 1], dir);
#else
    return sink(dir == 1 ? a[0] : a[n - 1], dir);
#endif
}

int pick_first(const int *a, int n) {
    return pick(a, n, 1);
}

int pick_last(const int *a, int n) {
#if MUTANT == 12
    return pick(a, n, -2);
#else
    return pick(a, n, -1);
#endif
}
