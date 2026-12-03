/* Functions that end in a loop which never ends and does nothing: `for (;;) {}`.
 * The binary must get there the same way (a branch to itself), having made the same calls
 * and volatile accesses.  Plain stores made on the way in are not observable any more
 * (GCC drops them). */
extern void work(int);
int g;
#define REG (*(volatile unsigned *)0x40000010)

void h_plain(void) {
    for (;;) {
    }
}

void h_while(int x) {
#if MUTANT == 1
    work(x + 1);
#else
    work(x);
#endif
    while (1)
        ;
}

/* The store before the loop is dead; the one on the other path is not. */
void h_cond(int x) {
    if (x) {
        g = 1;
#if MUTANT != 2
        for (;;) {
        }
#endif
    }
#if MUTANT == 3
    g = 3;
#else
    g = 2;
#endif
}

void h_reg(unsigned v) {
#if MUTANT == 4
    REG = v + 1;
#else
    REG = v;
#endif
    for (;;) {
    }
}

int h_ret(int x) {
#if MUTANT == 5
    for (;;) {
    }
#endif
    return x + 1;
}

__attribute__((noreturn)) void h_fail(const char *m) {
    (void)m;
    while (1) {
        ;
    }
}

int h_caller(int x) {
    if (x < 0) {
        h_fail("negative");
    }
#if MUTANT == 6
    return x + 2;
#else
    return x + 1;
#endif
}
