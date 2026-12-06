/* Loops of functions modelled on MicroPython's: `if_cond` (compile.c's c_if_cond), whose tail
   call to itself becomes a loop that negates a flag, inside which the loops of the `and`/`or`
   cases call it with the flag the path pinned (kept in a register or a frame cell); and
   `fmt_out` (mpprint.c's mp_vprintf, cut down), whose outer loop's head does nothing in
   registers before the head of the loop inside it, so that the two share one address.  Each
   MUTANT changes one function of the binary. */
#include <stdbool.h>
typedef struct node { unsigned kind_n; struct node *nodes[]; } node_t;
typedef struct { int next_label; void *emit; } comp_t;
bool is_false(node_t *pn);
bool is_true(node_t *pn);
void emit_jump(void *e, int label);
void emit_label(void *e, int label);
void emit_pop_jump_if(void *e, bool jump_if, int label);
void compile_node(comp_t *comp, node_t *pn);

/* c_if_cond */

void if_cond(comp_t *comp, node_t *pn, bool jump_if, int label) {
    if (is_false(pn)) {
        if (jump_if == false) {
            emit_jump(comp->emit, label);
        }
        return;
    } else if (is_true(pn)) {
        if (jump_if == true) {
            emit_jump(comp->emit, label);
        }
        return;
    } else if (pn != 0 && ((unsigned long)pn & 3) == 0) {
        int n = pn->kind_n >> 8;
        if ((pn->kind_n & 0xff) == 30) {
            if (jump_if == false) {
            logic1:;
                int label2 = comp->next_label++;
                for (int i = 0; i < n - 1; i++) {
#if MUTANT == 1
                    if_cond(comp, pn->nodes[i], jump_if, label2);
#else
                    if_cond(comp, pn->nodes[i], !jump_if, label2);
#endif
                }
                if_cond(comp, pn->nodes[n - 1], jump_if, label);
                emit_label(comp->emit, label2);
            } else {
            logic2:
                for (int i = 0; i < n; i++) {
#if MUTANT == 2
                    if_cond(comp, pn->nodes[i], !jump_if, label);
#else
                    if_cond(comp, pn->nodes[i], jump_if, label);
#endif
                }
            }
            return;
        } else if ((pn->kind_n & 0xff) == 29) {
            if (jump_if == false) {
                goto logic2;
            } else {
                goto logic1;
            }
        } else if ((pn->kind_n & 0xff) == 28) {
#if MUTANT == 3
            if_cond(comp, pn->nodes[0], jump_if, label);
#else
            if_cond(comp, pn->nodes[0], !jump_if, label);
#endif
            return;
        }
    }
    compile_node(comp, pn);
    emit_pop_jump_if(comp->emit, jump_if, label);
}


/* mp_vprintf: the scanning loop, flags and width, and a conversion. */
typedef struct { void *data; void (*print_strn)(void *data, const char *str, int len); } print_t;
int print_int(const print_t *print, int v, int flags, char fill, int width);

int fmt_out(const print_t *print, const char *fmt, const int *args) {
    int chrs = 0;
    for (;;) {
        {
            const char *f = fmt;
#if MUTANT == 4
            while (*f != '\0' && *f != '&') {
#else
            while (*f != '\0' && *f != '%') {
#endif
                ++f;
            }
            if (f > fmt) {
                print->print_strn(print->data, fmt, f - fmt);
#if MUTANT == 5
                chrs += f - fmt - 1;
#else
                chrs += f - fmt;
#endif
                fmt = f;
            }
        }
        if (*fmt == '\0') {
            break;
        }
        ++fmt;
        int flags = 0;
        char fill = ' ';
        while (*fmt != '\0') {
            if (*fmt == '-') {
                flags |= 1;
            } else if (*fmt == '+') {
                flags |= 2;
            } else if (*fmt == '0') {
                flags |= 4;
                fill = '0';
            } else {
                break;
            }
            ++fmt;
        }
        int width = 0;
        for (; '0' <= *fmt && *fmt <= '9'; ++fmt) {
#if MUTANT == 6
            width = width * 10 + *fmt - '1';
#else
            width = width * 10 + *fmt - '0';
#endif
        }
        if (*fmt == '\0') {
            break;
        }
        switch (*fmt) {
            case 'd':
                chrs += print_int(print, *args++, flags, fill, width);
                break;
            case 'c':
                print->print_strn(print->data, fmt, 1);
                chrs += 1;
                break;
            default:
                print->print_strn(print->data, "?", 1);
                chrs += 1;
                break;
        }
        ++fmt;
    }
    return chrs;
}
