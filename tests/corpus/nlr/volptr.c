/* A pointer that is itself volatile (`int *volatile p`, the qualifier after the `*`), moved
   inside a protected region and read after the jump back: the jump finds the value last
   stored, not the one of the push.  MicroPython's mp_execute_bytecode keeps its exception
   stack pointer so.  1: the pointer is not volatile, so the binary may keep it in a register
   that the jump back restores to its value at the push.  2: the pointee is volatile instead
   of the pointer (`volatile int *p`), which allows the same. */
typedef struct nlr_buf {
    struct nlr_buf *prev;
    void *ret_val;
    unsigned regs[10];
} nlr_buf_t;

unsigned nlr_push(nlr_buf_t *) __attribute__((returns_twice));
void nlr_pop(void);
int work(int);

int walk(int *base, const unsigned char *ops) {
#if MUTANT == 1
    int *p = base;
#elif MUTANT == 2
    volatile int *p = base;
#else
    int *volatile p = base;
#endif
    nlr_buf_t nlr;
    if (nlr_push(&nlr) == 0) {
        while (*ops != 0) {
            if (*ops++ == 1) {
                ++p;
            } else {
                work(*p);
            }
        }
        nlr_pop();
        return 0;
    }
    return *p;
}
