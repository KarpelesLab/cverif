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

struct state { void *saved; unsigned count; };
extern struct pair *get_pair(struct state *);

/* A whole pair cannot designate this unrelated local of the same size. */
void *save_pointer(void) {
    struct state s;
    struct pair *p = get_pair(&s);
    struct pair v = {1, 2};
    s.saved = 0;
    *p = v;
#if MUTANT == 3
    return (void *)1;
#else
    return s.saved;
#endif
}

struct table { unsigned count; struct pair slot; };
extern struct pair *get_slot(struct table *);

/* A whole pair can still designate a subobject of an exposed local. */
unsigned update_slot(void) {
    struct table t;
    struct pair *p = get_slot(&t);
    struct pair v = {1, 2};
    t.slot.x = 0;
    *p = v;
#if MUTANT == 3
    return 0;
#else
    return t.slot.x;
#endif
}
