#ifndef MUTANT
#define MUTANT 0
#endif

typedef struct Link {
    struct Link *next;
    unsigned short n;
    unsigned char *items;
} Link;

extern void visit(Link *, unsigned);

static inline __attribute__((always_inline)) void lookup(Link *s) {
    for (int i = 0; i < s->n; i++) {
        if (s->items[i] == 1) s->items[i] = 2;
    }
    for (int i = 0; i < s->n; i++) {
        if (s->items[i] == 3) s->items[i] = 4;
    }
    for (int i = 0; i < s->n; i++) {
        if (s->items[i] == 5) s->items[i] = 6 + MUTANT;
    }
}

static inline __attribute__((always_inline)) void walk(Link *first) {
    for (Link *s = first; s; s = s->next) visit(s, 1);
    for (Link *s = first; s; s = s->next) lookup(s);
    for (Link *s = first; s; s = s->next) visit(s, 2);
}

void wrapper(Link *first) {
    walk(first);
}
