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

/* MicroPython's `mp_repl_continue_with_input` (py/repl.c) with its `str_startswith_word`.
   (`is_ident` stands for `unichar_isident` of another unit: `noipa`, so that GCC knows
   nothing of it; clang has no `noipa`.)  The keyword matcher writes no memory, so the scan reads the input as it was
   at the entry.  gcc -O2 keeps the flag in r7 as the last match's `bool` result itself, where
   the source has `result != 0`. */
#ifdef __clang__
__attribute__((noinline))
#else
__attribute__((noipa))
#endif
_Bool is_ident(unsigned c) {
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '_' || (c >= '0' && c <= '9');
}

static _Bool startswith_word(const char *str, const char *head) {
    unsigned i;
    for (i = 0; str[i] && head[i]; i++) {
        if (str[i] != head[i]) {
            return 0;
        }
    }
    return head[i] == '\0' && (str[i] == '\0' || !is_ident(str[i]));
}

_Bool repl_continue(const char *input) {
    if (input[0] == '\0') {
        return 0;
    }
    _Bool starts_with_compound_keyword =
        input[0] == '@'
        || startswith_word(input, "if")
        || startswith_word(input, "while")
        || startswith_word(input, "for")
        || startswith_word(input, "try")
        || startswith_word(input, "with")
        || startswith_word(input, "def")
#if MUTANT == 3
        || !startswith_word(input, "class");
#else
        || startswith_word(input, "class");
#endif
    int n_paren = 0;
    int n_brack = 0;
    int n_brace = 0;
    int in_quote = 0;
    const char *i;
    for (i = input; *i; i++) {
        if (*i == '\'') {
            if ((in_quote == 0 || in_quote == 3) && i[1] == '\'' && i[2] == '\'') {
                i += 2;
                in_quote = 3 - in_quote;
            } else if (in_quote == 0 || in_quote == 1) {
                in_quote = 1 - in_quote;
            }
        } else if (*i == '"') {
            if ((in_quote == 0 || in_quote == 4) && i[1] == '"' && i[2] == '"') {
                i += 2;
                in_quote = 4 - in_quote;
            } else if (in_quote == 0 || in_quote == 2) {
                in_quote = 2 - in_quote;
            }
        } else if (*i == '\\' && (i[1] == '\'' || i[1] == '"' || i[1] == '\\')) {
            if (in_quote != 0) {
                i++;
            }
        } else if (in_quote == 0) {
            switch (*i) {
                case '(': n_paren += 1; break;
                case ')': n_paren -= 1; break;
                case '[': n_brack += 1; break;
                case ']': n_brack -= 1; break;
                case '{': n_brace += 1; break;
                case '}': n_brace -= 1; break;
                default: break;
            }
        }
    }
    if (in_quote == 3 || in_quote == 4) {
        return 1;
    }
    if ((n_paren > 0 || n_brack > 0 || n_brace > 0) && in_quote == 0) {
        return 1;
    }
    if (i[-1] == '\\') {
        return 1;
    }
#if MUTANT == 4
    if (starts_with_compound_keyword && i[-1] != '\n' && in_quote != 1) {
#else
    if (starts_with_compound_keyword && i[-1] != '\n') {
#endif
        return 1;
    }
    return 0;
}
