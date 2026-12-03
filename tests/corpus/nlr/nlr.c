/* Protected calls in the style of MicroPython's nlr: a buffer on the stack is handed to a
   function that returns once when called and once more, with a non-zero value, when a
   later callee jumps back.  Each MUTANT changes one function of the binary. */
typedef struct nlr_buf {
    struct nlr_buf *prev;
    void *ret_val;
    unsigned regs[10];
} nlr_buf_t;

unsigned nlr_push(nlr_buf_t *) __attribute__((returns_twice));
void nlr_pop(void);
int work(int);
void sink(int);

/* 1: the value handed back after the jump. */
int guarded(int a) {
    nlr_buf_t nlr;
    int r;
    if (nlr_push(&nlr) == 0) {
        r = work(a);
        nlr_pop();
    } else {
#if MUTANT == 1
        r = (int)nlr.ret_val + 1;
#else
        r = (int)nlr.ret_val;
#endif
    }
    return r;
}

/* 2: the buffer is not taken off the chain. */
int popped(int a) {
    nlr_buf_t nlr;
    if (nlr_push(&nlr) == 0) {
        int r = work(a);
#if MUTANT != 2
        nlr_pop();
#endif
        return r;
    }
    return -1;
}

/* 3: a call moved across the push: a jump out of it is caught, or is not. */
int ordered(int a) {
    nlr_buf_t nlr;
#if MUTANT == 3
    if (nlr_push(&nlr) == 0) {
        sink(a);
#else
    sink(a);
    if (nlr_push(&nlr) == 0) {
#endif
        int r = work(a);
        nlr_pop();
        return r;
    }
    return -1;
}

/* 4: a local the code changes after the push and reads after the jump: it is volatile, so
   the jump finds the changed value, not the one at the time of the push. */
int counted(int a) {
    nlr_buf_t nlr;
    volatile int n = a;
    if (nlr_push(&nlr) == 0) {
        n = a + 1;
        work(a);
        nlr_pop();
        return 0;
    }
#if MUTANT == 4
    return a;
#else
    return n;
#endif
}

/* 5: a local computed before the push and not changed after it keeps its value. */
int kept(int a, int b) {
    nlr_buf_t nlr;
    int k = a * 3 + b;
    if (nlr_push(&nlr) == 0) {
        work(a);
        nlr_pop();
        return 0;
    }
#if MUTANT == 5
    return a * 3;
#else
    return k;
#endif
}

/* 6: the push is made by a function the compiler puts inline. */
static inline int protect(nlr_buf_t *nlr, int a) {
    if (nlr_push(nlr) == 0) {
#if MUTANT == 6
        sink(a + 1);
#else
        sink(a);
#endif
        nlr_pop();
        return 0;
    }
    return 1;
}
int through(int a) {
    nlr_buf_t nlr;
    int failed = protect(&nlr, a);
    return failed ? (int)nlr.ret_val : a;
}

/* 7: which member of the buffer is read after the jump. */
int member(int a) {
    nlr_buf_t nlr;
    if (nlr_push(&nlr) == 0) {
        work(a);
        nlr_pop();
        return 0;
    }
#if MUTANT == 7
    return (int)nlr.prev;
#else
    return (int)nlr.ret_val;
#endif
}

/* 8: the protected call itself. */
int called(int a) {
    nlr_buf_t nlr;
    if (nlr_push(&nlr) == 0) {
#if MUTANT == 8
        work(a + 1);
#else
        work(a);
#endif
        nlr_pop();
        return 0;
    }
    return 1;
}

/* 9: what happens after the protected region, on the path where the jump came. */
int after(int a) {
    nlr_buf_t nlr;
    int failed = 1;
    if (nlr_push(&nlr) == 0) {
        work(a);
        nlr_pop();
        failed = 0;
    }
#if MUTANT == 9
    if (!failed) {
#else
    if (failed) {
#endif
        sink(a);
    }
    return failed;
}
