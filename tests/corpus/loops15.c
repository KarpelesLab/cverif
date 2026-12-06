/* A loop over the arguments of a call (modelled on MicroPython's
 * `compile_trailer_paren_helper` as gcc -O2 builds it): the list of arguments is either an
 * array the parser built or the one argument itself, kept in a local whose address the
 * call that finds the list was given.  Short of registers, gcc keeps the argument just read
 * in a cell of its frame across the calls of the body, and what the cell holds is a choice
 * between the local's contents and a read through the pointer, whose condition is about the
 * local's address: the value itself is never an address of the frame. */
typedef unsigned int size_t;
typedef unsigned int uint;
typedef size_t pn_t;

typedef struct {
    uint line;
    uint kind_num;
    pn_t nodes[];
} pns_t;

#define IS_STRUCT(pn) ((pn) != 0 && ((pn) & 3) == 0)
#define KIND(pns) ((pns)->kind_num & 0xff)
#define IS_STRUCT_KIND(pn, k) (IS_STRUCT(pn) && KIND((pns_t *)(pn)) == (k))
#define IS_ID(pn) (((pn) & 0xf) == 2)

enum { PN_arglist = 40, PN_star = 154, PN_dbl_star = 155, PN_argument = 156, PN_comp_for = 70 };
enum { FLAG_SINGLE = 1, FLAG_DOUBLE = 2 };

typedef struct { int error; } comp_t;

extern size_t extract_list(pn_t *pn, uint kind, pn_t **nodes);
extern void syntax_error(comp_t *comp, pn_t pn, const char *msg);
extern void compile_node(comp_t *comp, pn_t pn);
extern void comprehension(comp_t *comp, pns_t *pns, int kind);
extern void load_null(comp_t *comp);
extern void load_str(comp_t *comp, uint q);
extern void load_small_int(comp_t *comp, uint v);
extern void call_method(comp_t *comp, int n_pos, uint n_kw, uint flags);
extern void call_function(comp_t *comp, int n_pos, uint n_kw, uint flags);

#ifndef MUTANT
#define MUTANT 0
#endif

void paren_helper(comp_t *comp, pn_t pn_arglist, _Bool is_method_call, int n_positional_extra) {
    pn_t *args;
    size_t n_args = extract_list(&pn_arglist, PN_arglist, &args);
    int n_positional = n_positional_extra;
    uint n_keyword = 0;
    uint star_flags = 0;
    uint star_args = 0;
    for (size_t i = 0; i < n_args; i++) {
        if (IS_STRUCT(args[i])) {
            pns_t *pns_arg = (pns_t *)args[i];
            if (KIND(pns_arg) == PN_star) {
                if (star_flags & FLAG_DOUBLE) {
                    syntax_error(comp, (pn_t)pns_arg, "* arg after **");
                    return;
                }
                if (n_keyword) {
                    syntax_error(comp, (pn_t)pns_arg, "* arg after kwarg");
                    return;
                }
                if (i >= 30) {
                    syntax_error(comp, (pn_t)pns_arg, "too many args");
                    return;
                }
                star_flags |= FLAG_SINGLE;
                star_args |= (uint)1 << i;
                compile_node(comp, pns_arg->nodes[0]);
                n_positional++;
            } else if (KIND(pns_arg) == PN_dbl_star) {
                star_flags |= FLAG_DOUBLE;
                load_null(comp);
                compile_node(comp, pns_arg->nodes[0]);
                n_keyword++;
            } else if (KIND(pns_arg) == PN_argument) {
                if (!IS_STRUCT_KIND(pns_arg->nodes[1], PN_comp_for)) {
                    if (!IS_ID(pns_arg->nodes[0])) {
                        syntax_error(comp, (pn_t)pns_arg, "LHS of keyword arg must be an id");
                        return;
                    }
                    load_str(comp, pns_arg->nodes[0] >> 4);
#if MUTANT == 3
                    compile_node(comp, pns_arg->nodes[0]);
#else
                    compile_node(comp, pns_arg->nodes[1]);
#endif
                    n_keyword++;
                } else {
#if MUTANT == 4
                    comprehension(comp, (pns_t *)args[0], 3);
#else
                    comprehension(comp, pns_arg, 3);
#endif
                    n_positional++;
                }
            } else {
                goto normal_argument;
            }
        } else {
        normal_argument:
            if (star_flags & FLAG_DOUBLE) {
                syntax_error(comp, args[i], "positional arg after **");
                return;
            }
            if (n_keyword > 0) {
#if MUTANT == 2
                syntax_error(comp, args[0], "positional arg after keyword arg");
#else
                syntax_error(comp, args[i], "positional arg after keyword arg");
#endif
                return;
            }
#if MUTANT == 1
            compile_node(comp, args[0]);
#else
            compile_node(comp, args[i]);
#endif
            n_positional++;
        }
    }
    if (star_flags != 0) {
        load_small_int(comp, star_args);
    }
    if (is_method_call) {
        call_method(comp, n_positional, n_keyword, star_flags);
    } else {
        call_function(comp, n_positional, n_keyword, star_flags);
    }
}
