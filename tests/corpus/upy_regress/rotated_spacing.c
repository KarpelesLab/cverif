/* An inlined output loop with a test at the bottom of the machine loop. */

extern void print(void *out, const char *word);
extern void word_len(unsigned word, unsigned *len);
extern int show_word(unsigned word);
extern void line_break(void *out);
extern int skip_word(unsigned word);
extern const char *get_word(unsigned word);
extern int measure_spaces(int pos);

static void print_list(void *out, unsigned first, unsigned last) {
    int pos = 64;
    for (unsigned word = first; word < last; word++) {
        if (skip_word(word)) {
            continue;
        }
        unsigned len;
        word_len(word, &len);
        if (show_word(word)) {
            int spaces = measure_spaces(pos);
            if (spaces < 2) {
                spaces += 16;
            }
            if (pos + spaces + len <= 64) {
                for (int j = 0; j < spaces; j++) {
                    print(out, " ");
                }
                print(out, get_word(word));
                pos += spaces + len;
            } else {
                line_break(out);
                print(out, get_word(word));
                pos = len;
            }
        }
    }
    print(out, "\n");
}

unsigned complete_words(void *out, unsigned first, unsigned last) {
    for (unsigned i = first; i < last; i++) {
        if (!skip_word(i)) {
            first = i;
            break;
        }
    }
    if (first == last) {
        return 0;
    }
    print_list(out, first, last);
    return 1;
}
