/* Internal functions clang compiles with another calling convention, in the shape of
 * MicroPython's emit_write_bytecode_byte_obj (every caller passes the same constants to
 * two parameters: clang drops them and passes the last argument second) and
 * compile_scope_func_lambda_param (a last parameter only discarded: clang does not pass it,
 * and the caller keeps its own data in the stack word that would have carried it).
 *
 * MUTANT 1: a caller passes another value.
 * MUTANT 2: the discarded parameter decides the result, for values no caller passes.
 * MUTANT 3: the discarded parameter is used. */
#ifndef MUTANT
#define MUTANT 0
#endif

typedef struct {
    unsigned char *code;
    unsigned len, used, stack, max_stack;
    int *consts;
    unsigned nconsts;
} emit_t;

void grow(emit_t *e);

/* The index of `obj` in the table of constants, added if it is not there. */
static __attribute__((noinline)) unsigned use_const(emit_t *e, int obj) {
    for (unsigned i = 0; i < e->nconsts; ++i) {
        if (e->consts[i] == obj) {
            return i;
        }
    }
    if (e->nconsts == e->len) {
        grow(e);
    }
    e->consts[e->nconsts] = obj;
    return e->nconsts++;
}

static __attribute__((noinline)) void put_byte(emit_t *e, int stack_adj, unsigned char b) {
    e->stack += stack_adj;
    if (e->stack > e->max_stack) {
        e->max_stack = e->stack;
    }
    e->code[e->used++] = b;
}

/* Every caller passes stack_adj = 1 and b = 35: clang drops both and passes obj second. */
static __attribute__((noinline)) void put_obj(emit_t *e, int stack_adj, unsigned char b, int obj) {
    unsigned n = use_const(e, obj);
    put_byte(e, stack_adj, b);
    e->code[e->used++] = (unsigned char)n;
}

void load_obj(emit_t *e, int obj) {
    put_obj(e, 1, 35, obj);
}

void load_small(emit_t *e, int v) {
#if MUTANT == 1
    put_obj(e, 1, 35, v + 1);
#else
    put_obj(e, 1, 35, v * 2 + 1);
#endif
}

/* `last` is never used: clang does not pass it. */
static __attribute__((noinline)) int param(emit_t *e, int pn, int name, int star, int last) {
    (void)last;
#if MUTANT == 2
    if (last != name + 2) {
        return 0;
    }
#endif
#if MUTANT == 3
    pn += last;
#endif
    if (pn == name) {
        e->stack++;
        return 1;
    }
    if (pn == star) {
        e->max_stack++;
        return 2;
    }
    return 3;
}

int params(emit_t *e, int a, int b) {
    int r = param(e, a, 66, 67, 68);
    r += param(e, b, 72, 73, 74);
    return r;
}
