/* Loops whose test gcc -O2 makes again at the end of some arms of the body (jump threading),
   the binary going on into the next iteration from there (`verify::loops`, "Copies of a loop
   head entered by jumps").  Built with -DMUTANT=n, the binary differs from the source as the
   #if says (see tests/loops5.rs). */

#ifndef MUTANT
#define MUTANT 0
#endif

#define EOF_CHAR ((unsigned)-1)

struct lexer {
    unsigned chr0, chr1, chr2;
    unsigned nested;
};

void next_char(struct lexer *lex);
int is_space(unsigned c);

/* MicroPython's `skip_whitespace` (py/lexer.c). */
int skip_ws(struct lexer *lex, int stop_at_newline) {
    while (lex->chr0 != EOF_CHAR) {
        if (lex->chr0 == '\n') {
#if MUTANT == 1
            if (stop_at_newline && lex->nested != 0) {
#else
            if (stop_at_newline && lex->nested == 0) {
#endif
                return 1;
            }
            next_char(lex);
#if MUTANT == 2
            next_char(lex);
#endif
        } else if (is_space(lex->chr0)) {
            next_char(lex);
        } else if (lex->chr0 == '#') {
            next_char(lex);
            while (lex->chr0 != EOF_CHAR && lex->chr0 != '\n') {
                next_char(lex);
            }
#if MUTANT == 3
        } else if (lex->chr0 == '\\' && lex->chr1 == '\r') {
#else
        } else if (lex->chr0 == '\\' && lex->chr1 == '\n') {
#endif
            next_char(lex);
            next_char(lex);
        } else {
            break;
        }
    }
    return 0;
}

/* Bracket depth outside double quotes, a flag toggled by `q = !q`. */
int depth(const char *s) {
    int n = 0, q = 0;
    for (; *s; s++) {
        if (*s == '"') {
#if MUTANT == 4
            q = 1;
#else
            q = !q;
#endif
        } else if (!q) {
            switch (*s) {
#if MUTANT == 6
            case '(': n += s[1] == '"' ? 2 : 1; break;
#else
            case '(': n++; break;
#endif
            case ')': n--; break;
#if MUTANT == 5
            case '[': n += 3; break;
#else
            case '[': n += 2; break;
#endif
            case ']': n -= 2; break;
            default: break;
            }
        }
    }
    return q ? -1 : n;
}

/* Quotes of two kinds, one of them tripled, and comments outside them (the scan of
   MicroPython's `mp_repl_continue_with_input`, reduced): gcc -O2 makes a copy of the loop
   for each quote state and jumps between them half-way through iterations. */
int quotes(const char *s) {
    int q = 0, k = 0;
    for (; *s; s++) {
        if (*s == '\'') {
            if (q == 0 && s[1] == '\'' && s[2] == '\'') {
                s += 2;
#if MUTANT == 7
                q = 1;
#else
                q = 3;
#endif
            } else if (q == 3 && s[1] == '\'' && s[2] == '\'') {
                s += 2;
#if MUTANT == 10
                q = 2;
#else
                q = 0;
#endif
            } else if (q == 0 || q == 1) {
#if MUTANT == 9
                q = 1;
#else
                q = 1 - q;
#endif
            }
        } else if (*s == '\\' && s[1] != 0) {
            if (q != 0) {
                s++;
            }
        } else if (q == 0 && *s == '#') {
#if MUTANT == 8
            k += 2;
#elif MUTANT == 11
            k += k == 1000 ? 2 : 1;
#else
            k++;
#endif
        }
    }
    return q * 16 + k;
}

_Bool str_startswith_word(const char *str, const char *head);

/* MicroPython's `mp_repl_continue_with_input` (py/repl.c): two
   kinds of quote, each single or tripled, an escape, and three kinds of bracket counted
   outside quotes.  gcc -O2 makes a copy of the scan for each quote state and threads the
   jumps between them half-way through iterations. */
_Bool repl_continue(const char *input) {
    if (input[0] == '\0') {
        return 0;
    }
    _Bool starts_with_compound_keyword =
        input[0] == '@'
        || str_startswith_word(input, "if")
        || str_startswith_word(input, "while")
        || str_startswith_word(input, "for")
        || str_startswith_word(input, "try")
        || str_startswith_word(input, "with")
        || str_startswith_word(input, "def")
        || str_startswith_word(input, "class")
        || str_startswith_word(input, "async");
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
#if MUTANT == 13
                in_quote = i - input == 1000 ? 2 : 4 - in_quote;
#else
                in_quote = 4 - in_quote;
#endif
            } else if (in_quote == 0 || in_quote == 2) {
                in_quote = 2 - in_quote;
            }
        } else if (*i == '\\' && (i[1] == '\'' || i[1] == '"' || i[1] == '\\')) {
            if (in_quote != 0) {
                i++;
            }
        } else if (in_quote == 0) {
            switch (*i) {
#if MUTANT == 12
                case '(': n_paren += n_paren == 1000 ? 2 : 1; break;
#else
                case '(': n_paren += 1; break;
#endif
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
    if (starts_with_compound_keyword && i[-1] != '\n') {
        return 1;
    }
    return 0;
}
