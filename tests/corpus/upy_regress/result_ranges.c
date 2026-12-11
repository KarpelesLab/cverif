/* Callees whose source returns one of a few values.
 *
 * A compiler that sees the callee fits the caller's tests of the result to the values it
 * can return: GCC turns `if (r >= 0) return r;` after `r = step(c)` into `r != -1`, step
 * returning -1, 0 or one of 1 to 5 (MicroPython's readline over readline_process_char),
 * and `if (ret & 0x100) return ret;` after `ret = run_one(buf)` into `return 0x100`, run_one
 * giving `ret` no other value with that bit (pyexec_friendly_repl over
 * parse_compile_execute).  Comparing the calls as calls, the source side has to know the
 * same thing about the results. */

extern int next(void);
extern int ext(void);
extern int setjmp_like(void *buf) __attribute__((returns_twice));
extern void keep(int *p);

int state;

__attribute__((noinline)) int step(int c) {
    while (state > 100) {
        state = ext();
    }
    if (1 <= c && c <= 5 && state == 0) {
        return c;
    } else if (c == 3) {
        return c;
    } else if (c == '\r') {
        return 0;
    }
    state = c;
    return -1;
}

int pump(void) {
    for (;;) {
        int r = step(next());
        if (r >= 0) {
            return r;
        }
    }
}

/* The same, with one more value the caller must loop on (mutant 1 builds the binary from
 * a copy of the callee without it). */
__attribute__((noinline)) int step_wide(int c) {
    while (state > 100) {
        state = ext();
    }
    if (1 <= c && c <= 5 && state == 0) {
        return c;
    } else if (c == 3) {
        return c;
    } else if (c == '\r') {
        return 0;
    } else if (c == 'x') {
        return 9;
#if MUTANT != 1
    } else if (c == '\t') {
        return -2;
#endif
    }
    state = c;
    return -1;
}

int pump_wide(void) {
    for (;;) {
        int r = step_wide(next());
        if (r >= 0) {
            return r;
        }
    }
}

__attribute__((noinline)) int run_one(void *buf) {
    int ret = 0;
    if (setjmp_like(buf) == 0) {
        ext();
        ret = 0;
    } else if (ext()) {
        ret = 0x100;
    } else {
        ret = 1;
    }
    return ret;
}

int repl(void *buf) {
    for (;;) {
        int ret = run_one(buf);
        if (ret & 0x100) {
            return ret;
        }
        ext();
    }
}

/* The same, with one more value that has the bit (mutant 2 builds the binary from a copy
 * of the callee without it). */
__attribute__((noinline)) int run_wide(void *buf) {
    int ret = 0;
    if (setjmp_like(buf) == 0) {
        ext();
        ret = 0;
    } else if (ext()) {
        ret = 0x100;
    } else {
#if MUTANT == 2
        ret = 2;
#else
        ret = 0x101;
#endif
    }
    return ret;
}

int repl_wide(void *buf) {
    for (;;) {
        int ret = run_wide(buf);
        if (ret & 0x100) {
            return ret;
        }
        ext();
    }
}

struct base {
    int native;
    const struct base *parent;
};

/* The count could be incremented in a build with multiple inheritance. With a
 * single parent, every return is count or count + 1. */
static __attribute__((noinline)) int native_bases(const struct base *b) {
    int count = 0;
    for (; b; b = b->parent) {
        if (b->native) {
            return count + 1;
        }
    }
    return count;
}

int check_bases(const struct base *b) {
    int count = native_bases(b);
    if (count > 1) {
        return ext();
    }
    return count;
}

/* --- for the analysis alone --- */

/* Constants, one of them negated. */
int r_consts(int x) {
    if (x > 3) {
        return 7;
    }
    return -1;
}

/* A parameter is anything. */
int r_param(int x) {
    return x;
}

/* A parameter narrowed by tests on the way to each return. */
int r_tested(int x) {
    if (x < 10 && x > 2) {
        return x;
    }
    if (!(x != 20)) {
        return x;
    }
    return 0;
}

/* The tests do not narrow on the side of `&&` that may have failed. */
int r_and_false(int x) {
    if (x < 10 && x > 2) {
        return 0;
    }
    return x;
}

/* Assigned in the condition that tests it. */
int r_assigned_in_test(int x) {
    if (x < 10 && (x = ext())) {
        return x;
    }
    return 0;
}

/* Reassigned after the test. */
int r_retested(int x) {
    if (x != 4) {
        return 0;
    }
    x = ext();
    return x;
}

/* Its address is taken: a callee may change it after the test. */
int r_addressed(int x) {
    if (x != 4) {
        return 0;
    }
    keep(&x);
    return x;
}

/* A loop that changes the value after the test. */
int r_loop(int x) {
    int y = 1;
    while (ext()) {
        y++;
    }
    return y;
}

/* A loop that keeps it among constants. */
int r_loop_kept(int x) {
    int y = 1;
    while (ext()) {
        y = y == 1 ? 2 : 1;
        if (ext()) {
            y = 3;
        }
    }
    return y;
}

/* Changed after a call that may return twice, and read after its second return. */
int r_twice(void *buf) {
    int y = 1;
    if (setjmp_like(buf)) {
        return y;
    }
    y = 2;
    ext();
    return y;
}

/* Truncated on return: 300 does not fit. */
unsigned char r_narrowed(int x) {
    int y = 4;
    if (x) {
        y = 300;
    }
    return y;
}

/* Kept on return: every value fits. */
unsigned char r_widened(int x) {
    int y = 4;
    if (x) {
        y = 200;
    }
    return y;
}

/* Compared through a conversion that keeps every value. */
long long r_converted(signed char c) {
    if (c >= -3LL && c <= 3LL) {
        return c;
    }
    return 9;
}

/* Compared through a conversion that does not keep every value (a negative c becomes a
 * large one): not narrowed. */
int r_unsigned_compare(int c) {
    if ((unsigned)c < 4u) {
        return c;
    }
    return 9;
}

/* A value read before it is set on one way. */
int r_unset(int x) {
    int y;
    if (x) {
        y = 3;
    }
    return y;
}

unsigned r_subtract(unsigned d) {
    if (1u <= d && d <= 4u) {
        return 9u - d;
    }
    return 12;
}

unsigned r_wrap(int c) {
    unsigned n = (unsigned)-1;
    if (c) {
        n = 1u;
    }
    return n + 1u;
}
