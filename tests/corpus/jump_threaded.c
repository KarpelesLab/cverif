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
#else
            k++;
#endif
        }
    }
    return q * 16 + k;
}
