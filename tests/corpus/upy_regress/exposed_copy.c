struct pair { unsigned x, y; };
extern struct pair *prepare(struct pair *);

/* The callee can return either element, or a pointer outside the array.
   A whole record cannot straddle the start or end of the array. */
unsigned load_pair(void) {
    struct pair t[2];
    struct pair *p = prepare(t);
    struct pair v;
    v = *p;
#if MUTANT == 1
    if ((unsigned)p + sizeof(unsigned) == (unsigned)t) {
        return 0;
    }
#elif MUTANT == 2
    if (p == &t[1]) {
        return 0;
    }
#endif
    return v.y;
}

unsigned store_pair(void) {
    struct pair t;
    struct pair *p = prepare(&t);
    struct pair v = {1, 2};
    *p = v;
#if MUTANT == 1
    if ((unsigned)p == (unsigned)&t.y) {
        return 0;
    }
#elif MUTANT == 2
    if (p == &t) {
        return 0;
    }
#endif
    return t.x;
}
