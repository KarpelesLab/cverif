/* Internal functions whose callers only pass values they told from zero on the way to the
   call: the compiler may know the parameter is not zero (gcc -O2 drops `level &&` from the
   first test of the loop in MicroPython's evaluate_relative_import), and the functions are
   verified for those values only. */
int next(void);

static __attribute__((noinline)) int scale(int n, int v) {
    /* Never reached: whatever it returns, the function is the same for its callers. */
#if MUTANT == 1
    if (n == 0) {
        return 8;
    }
#else
    if (n == 0) {
        return 7;
    }
#endif
#if MUTANT == 2
    return v / n + 2;
#else
    return v / n + 1;
#endif
}

/* Passes its own parameter on: nonzero because every call of it passes a nonzero value. */
static __attribute__((noinline)) int relay(int n, int v) {
    return scale(n, v) + 1;
}

int use_tested(int n, int v) {
    if (n == 0) {
        return 0;
    }
    return scale(n, v);
}

int use_loop(int n, int v) {
    int s = 0;
    while (n) {
        s += relay(n, v);
        n >>= 1;
    }
    return s;
}

/* Tested, then assigned before the call: nothing is known of `pick`'s parameter. */
static __attribute__((noinline)) int pick(int n) {
#if MUTANT == 3
    if (n == 0) {
        return 8;
    }
#else
    if (n == 0) {
        return 7;
    }
#endif
    return 100 / n;
}

int use_reassigned(int n) {
    if (n) {
        n = next();
        return pick(n);
    }
    return 0;
}
