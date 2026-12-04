/* A callee whose source never returns zero.
 *
 * Seeing that size_of raises an error where the size would be zero, clang drops the test
 * before the first round of the caller's `while (n--)` copy: the loop runs once before the
 * count is tested.  Comparing the call to size_of as a call, the source side has to know
 * the same thing about its result (MicroPython's mp_binary_set_val and
 * mp_binary_get_size). */
typedef unsigned int u32;

extern void bad_kind(int kind) __attribute__((noreturn));
extern void keep(u32 *p);
extern int setjmp_like(void *buf) __attribute__((returns_twice));
extern int ext(void);

__attribute__((noinline)) u32 size_of(int kind) {
    u32 size = 0;
    switch (kind) {
        case 'b':
            size = 1;
            break;
        case 'h':
            size = 2;
            break;
        case 'i':
        case 'l':
            size = 4;
            break;
    }
    if (size == 0) {
        bad_kind(kind);
    }
    return size;
}

/* The same function, except that it may return zero (mutant 1 builds the binary from a
 * copy that raises the error). */
__attribute__((noinline)) u32 size_or_zero(int kind) {
    u32 size = 0;
    switch (kind) {
        case 'b':
            size = 1;
            break;
        case 'h':
            size = 2;
            break;
        case 'i':
        case 'l':
            size = 4;
            break;
    }
#if MUTANT == 1
    if (size == 0) {
        bad_kind(kind);
    }
#endif
    return size;
}

void copy_back(int kind, unsigned char *dst, const unsigned char *src) {
    u32 n = size_of(kind);
    src += n;
    while (n--) {
#if MUTANT == 2
        *dst++ = *--src + 1;
#else
        *dst++ = *--src;
#endif
    }
}

void copy_back_zero(int kind, unsigned char *dst, const unsigned char *src) {
    u32 n = size_or_zero(kind);
    src += n;
    while (n--) {
        *dst++ = *--src;
    }
}

/* --- for the analysis alone --- */

/* A nonzero constant on every return. */
int nz_const(int x) {
    if (x > 3) {
        return 7;
    }
    return -1;
}

/* A parameter is anything. */
int nz_param(int x) {
    return x;
}

/* Tested, and reassigned after the test. */
int nz_retested(int x) {
    int y = x;
    if (y == 0) {
        bad_kind(0);
    }
    y = ext();
    return y;
}

/* Tested on one side only. */
int nz_one_side(int x) {
    int y = x;
    if (y != 0) {
        return y;
    }
    return y;
}

/* Tested the other way round: nonzero on both returns. */
int nz_both_sides(int x) {
    int y = x;
    if (!y) {
        return 1;
    }
    return y;
}

/* Its address is taken: a callee may change it after the test. */
u32 nz_addressed(int x) {
    u32 y = x;
    if (y == 0) {
        bad_kind(0);
    }
    keep(&y);
    return y;
}

/* A loop that decrements the value after the test. */
u32 nz_loop(u32 n) {
    u32 y = n;
    if (y == 0) {
        bad_kind(0);
    }
    while (ext()) {
        y--;
    }
    return y;
}

/* A loop that keeps it nonzero. */
u32 nz_loop_kept(u32 n) {
    u32 y = n;
    if (y == 0) {
        bad_kind(0);
    }
    while (ext()) {
        y = 3;
    }
    return y;
}

/* Truncated on return: 256 is nonzero, (unsigned char)256 is not. */
unsigned char nz_narrowed(u32 n) {
    u32 y = n;
    if (y == 0) {
        bad_kind(0);
    }
    return y;
}

/* A function that may return twice. */
int nz_twice(void *buf) {
    int y = 1;
    if (setjmp_like(buf)) {
        return y;
    }
    y = 0;
    ext();
    return 2;
}
