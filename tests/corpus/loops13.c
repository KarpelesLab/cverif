/* Loops whose source stores a cell of memory at every iteration where the binary keeps it in
   a register and stores it once, after the loop (gcc -O2's store sinking: nothing the loop
   reads may be the cell), so that at the loop head the two sides' memory differs
   (`tests/loops13.rs`).  And loops where it may not do so: a call that may read the cell, a
   read through a pointer that may point to it.  Mutants keep the cell in a local and store
   it late or wrong: past a call, past a read that may alias it, not at all, or one off; some
   only after a thousand iterations, beyond what exploration path by path reaches. */
#include <stddef.h>
#include <stdint.h>

typedef struct {
    const int16_t *items;
    size_t total;
} acc_t;

void sum_into(acc_t *a, size_t n) {
#if MUTANT == 1
    size_t t = a->total;
    for (size_t i = 0; i < n; i++) {
        t += a->items[i];
    }
#elif MUTANT == 2
    size_t t = a->total;
    for (size_t i = 0; i < n; i++) {
        t += a->items[i];
    }
    a->total = t + 1;
#elif MUTANT == 6
    size_t t = a->total;
    for (size_t i = 0; i < n; i++) {
        t += a->items[i];
    }
    if (n < 1000) {
        a->total = t;
    }
#elif MUTANT == 7
    size_t t = a->total;
    for (size_t i = 0; i < n; i++) {
        t += a->items[i];
    }
    a->total = t + (n >= 1000);
#else
    for (size_t i = 0; i < n; i++) {
        a->total += a->items[i];
    }
#endif
}

void note(acc_t *a);

/* The callee may read the total: the binary stores it before every call. */
void sum_note(acc_t *a, size_t n) {
#if MUTANT == 3
    size_t t = a->total;
    for (size_t i = 0; i < n; i++) {
        t += a->items[i];
        if (a->items[i] < 0) {
            note(a);
        }
    }
    a->total = t;
#elif MUTANT == 8
    size_t t = a->total;
    for (size_t i = 0; i < n; i++) {
        t += a->items[i];
        if (a->items[i] < 0) {
            if (i < 1000) {
                a->total = t;
            }
            note(a);
        }
    }
    a->total = t;
#else
    for (size_t i = 0; i < n; i++) {
        a->total += a->items[i];
        if (a->items[i] < 0) {
            note(a);
        }
    }
#endif
}

/* `*q` may be the total: the binary reads it after storing the total. */
void sum_copy(acc_t *a, size_t n, const size_t *q, uint16_t *out) {
#if MUTANT == 4
    size_t t = a->total;
    for (size_t i = 0; i < n; i++) {
        t += a->items[i];
        out[i] = (uint16_t)*q;
    }
    a->total = t;
#elif MUTANT == 9
    size_t t = a->total;
    for (size_t i = 0; i < n; i++) {
        t += a->items[i];
        if (i < 1000) {
            a->total = t;
        }
        out[i] = (uint16_t)*q;
    }
    a->total = t;
#else
    for (size_t i = 0; i < n; i++) {
        a->total += a->items[i];
        out[i] = (uint16_t)*q;
    }
#endif
}

/* MicroPython's push_result_rule where the nodes cannot be the top of the stack (pointers
   rather than integers): the binary reads the top once and stores `top - n` after the loop,
   where the source pops (and stores the top) at every iteration. */
typedef struct pnode *pnode_t;
typedef struct {
    size_t top;
    pnode_t *stack;
} pstack_t;
typedef struct {
    size_t kind;
    pnode_t nodes[];
} node_t;

void pop_into(pstack_t *ps, node_t *pn, size_t n) {
#if MUTANT == 5
    size_t top = ps->top;
    for (size_t i = n; i > 0; i--) {
        pn->nodes[i - 1] = ps->stack[--top];
    }
    ps->top = top - 1;
#elif MUTANT == 10
    size_t top = ps->top;
    for (size_t i = n; i > 0; i--) {
        pn->nodes[i - 1] = ps->stack[--top];
    }
    ps->top = n < 1000 ? top : top + 1;
#else
    for (size_t i = n; i > 0; i--) {
        pn->nodes[i - 1] = ps->stack[--ps->top];
    }
#endif
}
