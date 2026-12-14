/* A call may save a pointer to the frame and may also change the guard.
 * The following call can run after frame release only if it cannot
 * touch a local, even indirectly (#110). */
unsigned __stack_chk_guard;
void __attribute__((noreturn)) __stack_chk_fail(void) {
    for (;;)
        ;
}

unsigned *saved;
extern void expose(unsigned *p);
typedef struct { unsigned first, second; } Output;

static inline void finish(Output *p) { p->second = p->first; }
static inline void read_saved(Output *p) { p->second = *saved; }
static inline void use_arg(Output *p, unsigned *arg) { p->second = arg != 0; }
static inline void noop(Output *p) { (void)p; }

void run(Output *p) {
    unsigned v = 3;
    expose(&v);
    finish(p);
    noop(p);
}

void run_saved(Output *p) {
    unsigned v = 3;
    expose(&v);
    read_saved(p);
}

void run_arg(Output *p) {
    unsigned v = 3;
    expose(&v);
    use_arg(p, saved);
}
