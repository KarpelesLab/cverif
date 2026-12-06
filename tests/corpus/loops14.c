/* A loop over the arguments of a call that sets bits in a flag word (modelled on
 * MicroPython's `compile_trailer_paren_helper`).  The flag word only ever has bits 0 and 1:
 * where the loop has tested bit 1 clear, gcc sets bit 0 by storing 1 (`star_flags = 1` for
 * `star_flags |= 1`), which is right only for a word with no other bit. */
typedef unsigned int size_t;
typedef unsigned int uint;

typedef struct {
    size_t kind;
    void *nodes[2];
} node_t;

enum { ARG_STAR = 154, ARG_DBL_STAR = 155, ARG_KEYWORD = 156 };
enum { FLAG_SINGLE = 1, FLAG_DOUBLE = 2 };

extern size_t extract_list(void **pn, node_t ***args);
extern void syntax_error(void *comp, node_t *pn, const char *msg);
extern void compile(void *comp, void *pn);
extern void load_null(void *comp);
extern void load_str(void *comp, size_t q);
extern void load_int(void *comp, size_t v);
extern void call(void *comp, int n_positional, uint n_keyword, uint star_flags);

#ifndef MUTANT
#define MUTANT 0
#endif

void call_args(void *comp, void *pn_arglist, int n_positional_extra) {
    node_t **args;
    size_t n_args = extract_list(&pn_arglist, &args);
    int n_positional = n_positional_extra;
    uint n_keyword = 0;
    uint star_flags = 0;
    size_t star_args = 0;
    for (size_t i = 0; i < n_args; i++) {
        node_t *a = args[i];
        if (a != 0 && ((size_t)a & 3) == 0 && a->kind == ARG_STAR) {
#if MUTANT == 1
            if (star_flags & FLAG_SINGLE) {
#else
            if (star_flags & FLAG_DOUBLE) {
#endif
                syntax_error(comp, a, "* arg after **");
                return;
            }
            if (n_keyword) {
                syntax_error(comp, a, "* arg after kwarg");
                return;
            }
            if (i >= 30) {
                syntax_error(comp, a, "too many args");
                return;
            }
#if MUTANT == 2
            star_flags |= FLAG_SINGLE | 4;
#else
            star_flags |= FLAG_SINGLE;
#endif
            star_args |= (size_t)1 << i;
            compile(comp, a->nodes[0]);
            n_positional++;
        } else if (a != 0 && ((size_t)a & 3) == 0 && a->kind == ARG_DBL_STAR) {
#if MUTANT == 3
            star_flags = FLAG_DOUBLE;
#else
            star_flags |= FLAG_DOUBLE;
#endif
            load_null(comp);
            compile(comp, a->nodes[0]);
            n_keyword++;
        } else if (a != 0 && ((size_t)a & 3) == 0 && a->kind == ARG_KEYWORD) {
            if (((size_t)a->nodes[0] & 15) != 2) {
                syntax_error(comp, a, "LHS of keyword arg must be an id");
                return;
            }
            load_str(comp, (size_t)a->nodes[0] >> 4);
            compile(comp, a->nodes[1]);
            n_keyword++;
        } else {
            if (star_flags & FLAG_DOUBLE) {
                syntax_error(comp, a, "positional arg after **");
                return;
            }
            if (n_keyword) {
                syntax_error(comp, a, "positional arg after keyword arg");
                return;
            }
            compile(comp, a);
            n_positional++;
        }
    }
    if (star_flags != 0) {
        load_int(comp, star_args);
    }
    call(comp, n_positional, n_keyword, star_flags);
}

/* The number of dots before a relative import's name (modelled on MicroPython's
 * `compile_import_from`): a counted loop whose body branches.  gcc tests a pointer that walks
 * the list against its end, which is the source's `i < n` only because the list, an object,
 * is not larger than half the address space; every way round the body reads `nodes[i]`. */
extern size_t extract_nodes(void **pn, void ***nodes);
extern void load_level(void *comp, uint level);

void import_level(void *comp, void *pn) {
    uint level = 0;
    void **nodes;
    size_t n = extract_nodes(&pn, &nodes);
    for (size_t i = 0; i < n; i++) {
#if MUTANT == 4
        if (nodes[i] == (void *)0x59a || i == 7) {
#else
        if (nodes[i] == (void *)0x59a) {
#endif
            level++;
        } else {
#if MUTANT == 5
            level += 2;
#else
            level += 3;
#endif
        }
    }
    load_level(comp, level);
}
