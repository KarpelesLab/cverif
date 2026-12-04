/* A scanner whose state variable is reflected about a constant (`q = 3 - q`), as
   MicroPython's mp_repl_continue_with_input keeps its quote state: the induction needs the
   guess that the state stays between the constants it is given or compared with.  Each
   MUTANT changes the binary only. */
#define Q_NONE 0
#define Q_1_SINGLE 1
#define Q_1_DOUBLE 2
#define Q_3_SINGLE 3
#define Q_3_DOUBLE 4
int open_brackets(const char *input) {
    int n_paren = 0;
    int in_quote = Q_NONE;
    const char *i;
    for (i = input; *i; i++) {
        if (*i == '\'') {
            if ((in_quote == Q_NONE || in_quote == Q_3_SINGLE) && i[1] == '\'' && i[2] == '\'') {
                i += 2;
#if MUTANT == 2
                in_quote = Q_3_SINGLE + in_quote;
#else
                in_quote = Q_3_SINGLE - in_quote;
#endif
            } else if (in_quote == Q_NONE || in_quote == Q_1_SINGLE) {
#if MUTANT == 1
                in_quote = Q_1_DOUBLE - in_quote;
#else
                in_quote = Q_1_SINGLE - in_quote;
#endif
            }
        } else if (*i == '"') {
            if ((in_quote == Q_NONE || in_quote == Q_3_DOUBLE) && i[1] == '"' && i[2] == '"') {
                i += 2;
                in_quote = Q_3_DOUBLE - in_quote;
            } else if (in_quote == Q_NONE || in_quote == Q_1_DOUBLE) {
                in_quote = Q_1_DOUBLE - in_quote;
            }
        } else if (in_quote == Q_NONE) {
            if (*i == '(') {
                n_paren += 1;
            } else if (*i == ')') {
                n_paren -= 1;
            }
        }
    }
#if MUTANT == 3
    return n_paren + (in_quote == Q_3_DOUBLE);
#else
    return n_paren + (in_quote != Q_NONE);
#endif
}
