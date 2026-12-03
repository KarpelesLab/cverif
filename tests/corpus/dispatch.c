/* Dispatch loops: a loop whose body is a `switch` of independent arms, each going back to
 * the head (an interpreter, a lexer, a format-string scanner).  Proving one needs a cut at
 * the head; a path through the whole function that goes round twice is not needed and, in
 * the large ones, not to be had.
 *
 * MUTANT=n builds a wrong binary (the verified source is always MUTANT 0). */

#ifndef MUTANT
#define MUTANT 0
#endif

typedef unsigned char u8;
typedef unsigned int u32;

extern int ext_call(int);
extern void ext_emit(int);
extern int ext_fetch(void *);

/* 1. A stack machine: twelve opcodes, program counter, stack pointer, accumulator. */
int vm_run(const u8 *code, int *stack) {
    const u8 *ip = code;
    int *sp = stack;
    int acc = 0;
    for (;;) {
        switch (*ip++) {
        case 0:
            return acc;
        case 1:
#if MUTANT == 1
            acc += *ip;
#else
            acc += *ip++;
#endif
            break;
        case 2:
            *sp++ = acc;
            break;
        case 3:
#if MUTANT == 2
            acc = *sp--;
#else
            acc = *--sp;
#endif
            break;
        case 4:
            acc = -acc;
            break;
        case 5:
            acc ^= sp[-1];
            break;
        case 6:
            ip += *ip;
            break;
        case 7:
#if MUTANT == 3
            if (acc != 0)
#else
            if (acc == 0)
#endif
                ip += *ip;
            else
                ip++;
            break;
        case 8:
            acc = ext_call(acc);
            break;
        case 9:
            ext_emit(acc);
#if MUTANT == 4
            acc = 0; /* falls into what the next arm does */
#endif
            break;
        case 10:
            acc <<= 1;
            break;
        case 11:
            sp[-1] += acc;
            break;
        default:
#if MUTANT == 5
            return -2;
#else
            return -1;
#endif
        }
    }
}

/* 2. The same with the state in a structure other code can see, saved before each call. */
struct vm {
    const u8 *ip;
    int *sp;
    int acc;
    u32 steps;
};

int vm_state(struct vm *vm) {
    const u8 *ip = vm->ip;
    int *sp = vm->sp;
    for (;;) {
        u8 op = *ip++;
        vm->steps++;
        if (op == 0) {
            vm->ip = ip;
            vm->sp = sp;
            return vm->acc;
        } else if (op == 1) {
            *sp++ = vm->acc;
        } else if (op == 2) {
#if MUTANT == 6
            vm->acc = *sp;
            --sp;
#else
            vm->acc = *--sp;
#endif
        } else if (op == 3) {
            vm->ip = ip;
            vm->sp = sp;
            vm->acc = ext_fetch(vm);
            ip = vm->ip;
            sp = vm->sp;
        } else if (op < 16) {
#if MUTANT == 7
            vm->acc += op + 1;
#else
            vm->acc += op;
#endif
        } else {
            vm->ip = ip;
            vm->sp = sp;
            return -1;
        }
    }
}

/* 3. A scanner: a state machine over a string, one state variable. */
int scan(const char *s) {
    int state = 0, n = 0;
    for (;;) {
        char c = *s++;
        switch (state) {
        case 0:
            if (c == 0)
                return n;
            if (c == '%')
                state = 1;
            break;
        case 1:
            if (c == 0)
                return -1;
            if (c == 'd' || c == 's') {
                n++;
                state = 0;
            } else if (c >= '0' && c <= '9') {
#if MUTANT == 8
                state = 0;
#else
                state = 2;
#endif
            } else {
                state = 0;
            }
            break;
        default:
            if (c == 0)
                return -1;
            if (c < '0' || c > '9') {
#if MUTANT == 9
                n += 2;
#else
                n++;
#endif
                state = 0;
            }
            break;
        }
    }
}

/* 4. A dispatch loop inside a region protected by a call that may return twice: the outer
 * loop re-arms the handler after an exception, as a bytecode interpreter does. */
typedef struct {
    void *regs[12];
    int val;
} jb_t;
extern unsigned jb_push(jb_t *) __attribute__((returns_twice));
extern void jb_pop(void);

struct xvm {
    const u8 *ip;
    const u8 *handler;
    int acc;
};

int vm_exc(struct xvm *vm) {
    for (;;) {
        jb_t jb;
        if (jb_push(&jb) == 0) {
            const u8 *ip = vm->ip;
            for (;;) {
                u8 op = *ip++;
                if (op == 0) {
                    jb_pop();
                    return vm->acc;
                } else if (op == 1) {
                    vm->acc++;
                } else if (op == 2) {
                    vm->ip = ip;
#if MUTANT == 10
                    vm->acc = ext_call(vm->acc + 1);
#else
                    vm->acc = ext_call(vm->acc);
#endif
                } else if (op == 3) {
                    vm->handler = ip + *ip;
                    ip++;
                } else {
                    vm->acc ^= op;
                }
            }
        } else {
            if (vm->handler == 0)
#if MUTANT == 11
                return jb.val + 1;
#else
                return jb.val;
#endif
            vm->ip = vm->handler;
            vm->handler = 0;
#if MUTANT == 12
            vm->acc = 0;
#else
            vm->acc = jb.val;
#endif
        }
    }
}
