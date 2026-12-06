/* A caller that keeps a value it read across calls of a function that writes no memory
 * (modelled on MicroPython's `scope_check_to_close_over`, which keeps `scope->parent` across
 * its calls of `scope_find`).  (Built with `-fno-ipa-ra`: GCC would otherwise keep `q` in r1 across
 * the calls, knowing the searches leave it alone, which the verifier knows only of callees
 * without loops.)  GCC, seeing that `find` only reads, folds the second read of
 * `scope->hits` into the first; `find_counting` writes, and the second read must be made. */
typedef struct scope {
    struct scope *parent;
    unsigned n;
    int *ids;
    int hits;
} scope_t;

#ifndef MUTANT
#define MUTANT 0
#endif

int find(const scope_t *s, int q) {
    int found = -1;
    for (unsigned i = 0; i < s->n; i++) {
        if (s->ids[i] == q) {
            found = (int)i;
            break;
        }
    }
    return found;
}

int find_counting(scope_t *s, int q) {
    for (unsigned i = 0; i < s->n; i++) {
        if (s->ids[i] == q) {
#if MUTANT != 1
            s->hits++;
#endif
            return (int)i;
        }
    }
    return -1;
}

extern void note(scope_t *s, int d);

/* The hits counted while the parents were searched: none, `find` counts nothing. */
void search_parents(scope_t *scope, int q) {
    int h = scope->hits;
    for (scope_t *s = scope->parent; s != 0; s = s->parent) {
        if (find(s, q) >= 0) {
#if MUTANT == 2
            note(s, scope->hits - h + 1);
#else
            note(s, scope->hits - h);
#endif
            return;
        }
    }
}

/* The same with a search that counts: `scope` may be one of the parents searched. */
void search_counting(scope_t *scope, int q) {
    int h = scope->hits;
    for (scope_t *s = scope->parent; s != 0; s = s->parent) {
        if (find_counting(s, q) >= 0) {
            note(s, scope->hits - h);
            return;
        }
    }
}
