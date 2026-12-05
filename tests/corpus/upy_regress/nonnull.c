/* A pointer the function dereferences before a loop and tests again inside it, in an inline
   helper: the compiler knows it is not null and drops the test.  And one the function only
   tests inside the loop, which the compiler must keep testing. */
#include <stddef.h>

#ifndef MUTANT
#define MUTANT 0
#endif

typedef struct {
    unsigned char kind;
    unsigned char pad;
    unsigned short line;
} node_t;

typedef struct {
    void *err;
    unsigned err_line;
    unsigned count;
} comp_t;

void *make_err(int k);
void *lookup(int i);

static void set_line(comp_t *c, const node_t *pn) {
    if (c->err_line == 0 && pn != NULL) {
#if MUTANT == 1
        c->err_line = pn->line + 1u;
#else
        c->err_line = pn->line;
#endif
    }
}

void declare_all(comp_t *c, const node_t *pn, int n) {
    int global = pn->kind == 3;
    for (int i = 0; i < n; i++) {
        void *id = lookup(i);
        if (id == NULL && !global) {
            if (c->err == NULL) {
                c->err = make_err(i);
                set_line(c, pn);
            }
        }
    }
}

void walk(comp_t *c, const node_t *pn, int n) {
    for (int i = 0; i < n; i++) {
        lookup(i);
#if MUTANT == 2
        c->err_line = pn->line;
#elif MUTANT == 3 || MUTANT == 4
        /* tested on the first round(s) only */
        if (i >= (MUTANT == 3 ? 1 : 100) || pn != NULL) {
            c->err_line = pn->line;
        } else {
            c->err_line = 7;
        }
#else
        if (pn != NULL) {
            c->err_line = pn->line;
        } else {
            c->err_line = 7;
        }
#endif
    }
}
