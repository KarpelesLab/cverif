struct state { unsigned count, top; unsigned *values; };
extern int permit(unsigned);
extern void start(struct state *);
extern void output(struct state *, unsigned);

__attribute__((noinline)) static unsigned pop(struct state *s) {
    return s->values[--s->top];
}

__attribute__((noinline)) static void send(struct state *s, unsigned v) {
    output(s, v);
}

void drain(void) {
    struct state s;
    if (!permit(1) || !permit(2) || !permit(3)) {
        return;
    }
    start(&s);
    while (s.count) {
        unsigned v = pop(&s);
#if MUTANT
        s.count -= 2;
#else
        s.count--;
#endif
        send(&s, v);
    }
}
