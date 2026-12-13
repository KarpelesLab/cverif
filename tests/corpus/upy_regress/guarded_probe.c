typedef struct { unsigned key, count; } Slot;
typedef struct { unsigned used, n; Slot *data; } Table;
extern int equal(unsigned, unsigned);
extern unsigned hash(unsigned);
extern unsigned grow(Table *, unsigned);

#if MUTANT == 2
#define DELETED 8
#else
#define DELETED 4
#endif

/* An ordered array or a hash table with empty (0) and deleted (4)
   keys. The probe resumes at the position returned by grow. */
Slot *search(Table *t, unsigned key, int ordered, int add) {
    if (ordered) {
        for (Slot *p = t->data, *end = p + t->n; p < end; ++p) {
            if (p->key == key || equal(p->key, key)) {
                return p;
            }
        }
        return 0;
    }
    unsigned h = hash(key);
    unsigned i = h % t->n;
    unsigned start = i;
    Slot *vacant = 0;
    for (;;) {
        Slot *p = t->data + i;
        if (!p->key) {
            if (add != 1) return 0;
            if (!vacant) vacant = p;
#if MUTANT == 1
            vacant->key = key + 1;
#else
            vacant->key = key;
#endif
            return vacant;
        } else if (p->key == DELETED) {
            if (!vacant) vacant = p;
        } else if (p->key == key || equal(p->key, key)) {
            return p;
        }
        i = (i + 1) % t->n;
        if (i == start) {
            if (add != 1) return 0;
            if (vacant) {
                vacant->key = key;
                return vacant;
            }
            i = start = grow(t, key);
        }
    }
}
