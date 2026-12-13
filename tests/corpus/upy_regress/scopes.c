/* A local whose block has ended is dead: a callee that was handed its address can no longer
 * use it, and the compiler may give its storage to a local declared later (GCC does, in
 * MicroPython's mp_obj_new_exception_msg_vlist: the one-element argument array of the last
 * call sits where the buffer for the decompressed message was).  While the block lasts the
 * object is reachable by every callee that may have kept its address, and no other local the
 * callee can reach may share its storage. */
extern void ext_fill(char *buf);
extern int ext_use(const char *s);
extern int ext_take(int *p);
extern unsigned *ext_pick(unsigned *a, unsigned *b);

/* A result used after the block can still point at live, but reading
 * through it cannot read the expired temporary. Only the alias with
 * live distinguishes the two orders of the load and store. */
unsigned s_after(void) {
    unsigned live = 1;
    unsigned *p;
    {
        unsigned tmp = 2;
        p = ext_pick(&tmp, &live);
    }
#if MUTANT == 8
    unsigned old = *p;
    live = 42;
    return old;
#else
    live = 42;
    return *p;
#endif
}

/* The buffer is dead at the last call. */
int s_scoped(int n) {
    int r = n;
    if (n > 3) {
        char buf[32];
        ext_fill(buf);
        r = ext_use(buf);
    }
#if MUTANT == 2
    int v = r + 1;
#else
    int v = r;
#endif
    return ext_take(&v);
}

/* The buffer lives until the function returns: ext_take may read it through the pointer
 * ext_fill kept, so `v` must not be put in its place (mutant 1 builds the binary from the
 * block-scoped form, whose `v` may share the buffer's storage). */
int s_live(int n) {
    int r = n;
#if MUTANT == 1
    if (n > 3) {
        char buf[32];
#else
    char buf[32];
    if (n > 3) {
#endif
        ext_fill(buf);
        r = ext_use(buf);
    }
    int v = r;
    return ext_take(&v);
}

/* A buffer of the loop body is dead at the end of each round, before the call after the
 * loop, and holds nothing of the round before when the next begins; what a round stores in
 * it is still compared at the round's calls. */
int s_rounds(int n) {
    int r = 0;
    for (int i = 0; i < n; i++) {
        char buf[16];
#if MUTANT == 4
        buf[0] = (char)(i + 1);
#else
        buf[0] = (char)i;
#endif
        ext_fill(buf);
        r += ext_use(buf);
    }
#if MUTANT == 3
    int v = r - 1;
#else
    int v = r;
#endif
    return ext_take(&v);
}

/* Jumping out of a block ends a local's lifetime as falling out does. */
int s_jump_out(unsigned n) {
    if (n > 2) {
        int a = 42;
        ext_take(&a);
        goto after;
    }
after:
    {
#if MUTANT == 5
        int b = 23;
#else
        int b = 22;
#endif
        return ext_take(&b);
    }
}

/* A jump inside the same block keeps v alive. The observer can use its address. */
extern int ext_observe(void);
int s_jump_in(unsigned n) {
    {
        int v = 1;
        ext_take(&v);
        if (n) {
#if MUTANT == 6
            v = 2;
#else
            v = 3;
#endif
            goto again;
        }
        v = 4;
again:
        return ext_observe();
    }
}

/* As in mp_execute_bytecode, each arm jumps back to the dispatch label. */
int s_dispatch(unsigned n) {
    unsigned a = 0;
    for (;;) {
dispatch:
        switch (n) {
            case 0:
                return a & 1;
            case 1: {
                int w;
                a += ext_take(&w);
                --n;
                goto dispatch;
            }
            default: {
#if MUTANT == 7
                int v = 2;
#else
                int v = 1;
#endif
                a += ext_take(&v);
                --n;
                goto dispatch;
            }
        }
    }
}
