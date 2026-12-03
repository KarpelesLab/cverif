/* Dispatch loops inside a region protected by a call that may return twice, in the shape of
   MicroPython's mp_execute_bytecode: the outer loop re-arms the region after each jump back,
   a volatile local tracks the innermost handler and is read after the jump, and a parameter
   is cleared after the push.  Each MUTANT changes one function of the binary. */
typedef struct nlr_buf {
    struct nlr_buf *prev;
    void *ret_val;
    unsigned regs[10];
} nlr_buf_t;

unsigned nlr_push(nlr_buf_t *) __attribute__((returns_twice));
void nlr_pop(void);
int work(int);
void *make_raise(void *);

struct st {
    const unsigned char *ip;
    int *sp;
    int *handlers;
    int n_state;
    void *out;
};

/* The interpreter.  1: the handler stack pointer is not volatile, so the binary may find the
   value of the push after the jump.  2: the handler resumes one byte further on.  3: the
   region is left without taking the buffer off the chain.  4: the exception object injected
   is not cleared.  5: the handler pushes the wrong member of the buffer.  6: an opcode that
   sets up a handler stores the wrong value. */
int interp(struct st *s, void *inject) {
    int *hs = s->handlers;
#if MUTANT == 1
    int *hp = hs + s->n_state;
#else
    int *volatile hp = hs + s->n_state;
#endif
    for (;;) {
        nlr_buf_t nlr;
    outer:
        if (nlr_push(&nlr) == 0) {
            const unsigned char *ip = s->ip;
            int *sp = s->sp;
            if (inject != 0) {
                void *e = inject;
#if MUTANT != 4
                inject = 0;
#endif
                e = make_raise(e);
                nlr_pop();
                nlr.ret_val = e;
                goto handler;
            }
            for (;;) {
                s->ip = ip;
                switch (*ip++) {
                case 0:
#if MUTANT != 3
                    nlr_pop();
#endif
                    s->sp = sp;
                    return 0;
                case 1:
                    *sp = work(*sp);
                    break;
                case 2:
                    ++hp;
#if MUTANT == 6
                    *hp = *ip++ + 1;
#else
                    *hp = *ip++;
#endif
                    break;
                case 3:
                    --hp;
                    break;
                case 4:
                    ++sp;
                    *sp = *ip++;
                    break;
                default:
                    --sp;
                    break;
                }
            }
        } else {
        handler:
            if (hp >= hs) {
#if MUTANT == 2
                s->ip += *hp + 1;
#else
                s->ip += *hp;
#endif
                --hp;
#if MUTANT == 5
                s->sp[0] = (int)nlr.prev;
#else
                s->sp[0] = (int)nlr.ret_val;
#endif
                goto outer;
            }
            s->out = nlr.ret_val;
            return 1;
        }
    }
}

/* The same without the volatile local: the handler only reads what the structure holds.
   7: the handler stores the value of the jump at the wrong place. */
int plain(struct st *s) {
    for (;;) {
        nlr_buf_t nlr;
        if (nlr_push(&nlr) == 0) {
            const unsigned char *ip = s->ip;
            for (;;) {
                unsigned char op = *ip++;
                if (op == 0) {
                    nlr_pop();
                    return 0;
                } else if (op == 1) {
                    s->ip = ip;
                    s->n_state = work(s->n_state);
                } else {
                    s->n_state += op;
                }
            }
        } else {
            if (s->handlers == 0) {
                return -1;
            }
#if MUTANT == 7
            s->handlers[1] = (int)nlr.ret_val;
#else
            s->handlers[0] = (int)nlr.ret_val;
#endif
            s->handlers = 0;
        }
    }
}

/* A counter kept in a volatile local across the jump: the handler returns how many calls
   were made before it.  8: the binary returns one more. */
int counted_loop(const unsigned char *p) {
    volatile int n = 0;
    nlr_buf_t nlr;
    if (nlr_push(&nlr) == 0) {
        while (*p != 0) {
            work(*p++);
            n = n + 1;
        }
        nlr_pop();
        return -1;
    }
#if MUTANT == 8
    return n + 1;
#else
    return n;
#endif
}
