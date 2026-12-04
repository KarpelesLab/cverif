/* A bytecode interpreter in the shape of MicroPython's mp_execute_bytecode, reduced: the
   region protected by a call that may return twice is re-armed by an outer `for (;;)` whose
   label the handler jumps back to, the dispatch loop is a label inside an inner `for (;;)`,
   an opcode decodes its operand in a loop of its own, and the handler unwinds a stack of
   exception blocks, resumes a finished `for` block or a `yield from` (storing the value of a
   call through a pointer read from memory: the order of the two is left open by the
   language), or catches the exception in a block of the bytecode and goes round the outer
   loop.  Each MUTANT changes one thing of the binary. */
typedef struct nlr_buf {
    struct nlr_buf *prev;
    void *ret_val;
    unsigned regs[10];
} nlr_buf_t;

unsigned nlr_push(nlr_buf_t *) __attribute__((returns_twice));
void nlr_pop(void);
int is_stop(void *);
int get_value(void *);
int call1(int);
void *make_raise(void *);

typedef struct {
    const unsigned char *handler;
    int *val_sp;
    void *prev_exc;
} exc_t;

struct cs {
    const unsigned char *ip;
    int *sp;
    exc_t *exc_stack;
    int exc_n;
    void *out;
};

extern volatile int pending;

/* 1: the operand decoded in a loop is shifted by 6.  2: the value of the `yield from` is
   stored one slot too high.  3: a finished `for` block resumes one byte early.  4: the
   exception caught is pushed in the wrong slot.  5: the handler unwinds blocks whose handler
   is at the exception's place too far (`<` for `<=`).  6: a pending exception is not
   looked at. */
int vm(struct cs *s, void *volatile inject) {
    exc_t *exc_stack = s->exc_stack;
    exc_t *volatile exc_sp = exc_stack + s->exc_n - 1;
    for (;;) {
        nlr_buf_t nlr;
    outer:
        if (nlr_push(&nlr) == 0) {
            const unsigned char *ip = s->ip;
            int *sp = s->sp;
            if (inject != 0 && *ip != 9) {
                void *e = inject;
                inject = 0;
                e = make_raise(e);
                nlr_pop();
                nlr.ret_val = e;
                goto handler;
            }
            for (;;) {
            dispatch:
                s->ip = ip;
                switch (*ip++) {
                case 0:
                    nlr_pop();
                    s->sp = sp;
                    return 0;
                case 1:
                    *sp = call1(*sp);
                    goto dispatch;
                case 2:
                    ++sp;
                    *sp = *ip++;
                    goto dispatch;
                case 3: {
                    unsigned u = 0;
                    unsigned char b;
                    do {
                        b = *ip++;
#if MUTANT == 1
                        u = (u << 6) | (b & 0x7f);
#else
                        u = (u << 7) | (b & 0x7f);
#endif
                    } while (b & 0x80);
                    ++sp;
                    *sp = (int)u;
                    goto dispatch;
                }
                case 4:
                    ++exc_sp;
                    exc_sp->handler = ip + *ip;
                    exc_sp->val_sp = sp;
                    ++ip;
                    goto dispatch;
                case 5:
                    --exc_sp;
                    goto dispatch;
                case 6: {
                    void *o = (void *)*sp--;
                    nlr_pop();
                    nlr.ret_val = make_raise(o);
                    goto handler;
                }
                default:
                    --sp;
                    break;
                }
#if MUTANT != 6
                if (pending != 0) {
                    s->ip = ip;
                    call1(pending);
                }
#endif
            }
        } else {
        handler:
            if (is_stop(nlr.ret_val)) {
                if (*s->ip == 7) {
#if MUTANT == 3
                    s->ip += 1;
#else
                    s->ip += 2;
#endif
                    s->sp -= 1;
                    goto outer;
                } else if (*s->ip == 9) {
#if MUTANT == 2
                    s->sp[1] = get_value(nlr.ret_val);
#else
                    *s->sp = get_value(nlr.ret_val);
#endif
                    s->ip++;
                    goto outer;
                }
            }
#if MUTANT == 5
            while (exc_sp >= exc_stack && exc_sp->handler < s->ip) {
#else
            while (exc_sp >= exc_stack && exc_sp->handler <= s->ip) {
#endif
                --exc_sp;
            }
            if (exc_sp >= exc_stack) {
                s->ip = exc_sp->handler;
                int *sp = exc_sp->val_sp;
                exc_sp->prev_exc = nlr.ret_val;
#if MUTANT == 4
                *sp = (int)nlr.ret_val;
#else
                *++sp = (int)nlr.ret_val;
#endif
                s->sp = sp;
            } else {
                s->out = nlr.ret_val;
                return 1;
            }
        }
    }
}
