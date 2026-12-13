struct step { unsigned code, count; };
extern unsigned more(void);
extern void first(unsigned), second(unsigned), third(unsigned), reverse(unsigned);

unsigned scan_steps(struct step *stack, unsigned start) {
    unsigned top = 1, total = 0;
    stack[0] = (struct step){0, start};
    while (top) {
        struct step s = stack[--top];
        unsigned n = s.count & 15;
        switch (s.code) {
            case 1:
                for (unsigned i = 0; i < n; ++i) {
#if MUTANT
                    first(i + 1);
#else
                    first(i);
#endif
                }
                break;
            case 2:
                for (unsigned i = 0; i < n; ++i) {
                    second(i);
                }
                break;
            case 3:
                for (unsigned i = 0; i < n; ++i) {
                    third(i);
                }
                break;
            case 4:
                for (unsigned i = n; i > 0; --i) {
                    reverse(i);
                }
                break;
            default:
                if (s.count) {
                    stack[top++] = (struct step){1, s.count - 1};
                }
        }
        if (more()) {
            stack[top++] = (struct step){more(), s.count + 1};
        }
        total += n;
    }
    return total;
}
