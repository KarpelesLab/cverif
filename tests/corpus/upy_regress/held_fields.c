#ifndef CHANGE
#define CHANGE 0
#endif

typedef struct {
    unsigned depth;
    unsigned balance;
} Stack;

extern void prepare(Stack *);

void trim(Stack *s, unsigned mask) {
    prepare(s);
    if (!s->balance) {
        return;
    }
    while (s->depth & mask) {
        s->depth -= 1 + (CHANGE == 1);
        s->balance -= 1 + (CHANGE == 2);
    }
}
