/* Four scans lead to one dispatch. One arm inlines a fifth loop,
   which writes digits backwards into a buffer. */
extern int emit(const char *, unsigned, unsigned, unsigned);

static inline __attribute__((always_inline))
int number(unsigned value, unsigned radix, unsigned min, unsigned flags) {
    char buf[16], *end = buf + 16;
    do {
        unsigned d = value % radix;
        value /= radix;
#if MUTANT == 2
        *--end = d + (d > 9 ? 'a' - 10 : '1');
#else
        *--end = d + (d > 9 ? 'a' - 10 : '0');
#endif
    } while (end > buf && value);
    return emit(end, buf + 16 - end, min, flags);
}

unsigned render(const char *text, const unsigned *args) {
    unsigned total = 0;
    for (;;) {
        const char *p = text;
        while (*p && *p != '%') ++p;
        if (p > text) {
#if MUTANT == 1
            total += emit(text, p - text, 1, 0);
#else
            total += emit(text, p - text, 0, 0);
#endif
            text = p;
        }
        if (!*text) break;
        ++text;
        unsigned flags = 0;
        while (*text) {
            if (*text == '-') flags |= 1;
            else if (*text == '+') flags |= 2;
            else if (*text == ' ') flags |= 4;
            else if (*text == '0') flags |= 8;
            else break;
            ++text;
        }
        unsigned width = 0;
        for (; *text >= '0' && *text <= '9'; ++text) width = width * 10 + *text - '0';
        unsigned precision = 0;
        if (*text == '.') {
            ++text;
            if (*text == '*') {
                ++text;
                precision = *args++;
            } else {
                for (; *text >= '0' && *text <= '9'; ++text) precision = precision * 10 + *text - '0';
            }
        }
        if (*text == 'l') ++text;
        if (!*text) break;
        switch (*text) {
        case 'x':
        case 'd':
            total += number(*args++, *text == 'd' ? 10 : 16, width, flags);
            break;
        case 'a':
            total += emit("any", 3, precision, flags);
            break;
        default:
            total += emit(text, 1, width, flags);
        }
        ++text;
    }
    return total;
}
