extern unsigned strlen(const char *);
extern unsigned *lookup(unsigned);
extern void write_slot(unsigned *);
extern unsigned *give_slot(unsigned *);

static inline __attribute__((always_inline)) unsigned read_slot(void) {
    unsigned value;
    write_slot(&value);
    return value;
}

/* lookup cannot return the address of the future read_slot local. */
unsigned earlier(const char *s) {
    unsigned *p = lookup(strlen(s));
    unsigned v = read_slot();
    return *p + v;
}

/* give_slot can return &v. In that case the store changes v. */
unsigned same_call(const char *s) {
    unsigned v = strlen(s);
    unsigned *p = give_slot(&v);
    unsigned old = v;
    *p = 1;
#ifdef MUTANT
    return old;
#else
    return v;
#endif
}

/* A pointer written through an argument has the same lifetime constraint
   as a returned pointer. */
extern void lookup_into(unsigned, unsigned **);
extern void give_slot_into(unsigned *, unsigned **);

unsigned earlier_write(const char *s) {
    unsigned *p;
    lookup_into(strlen(s), &p);
    unsigned *saved = p;
    unsigned v = read_slot();
    return *saved + v;
}

unsigned same_call_write(const char *s) {
    unsigned v = strlen(s);
    unsigned *p;
    give_slot_into(&v, &p);
    unsigned old = v;
    *p = 1;
#ifdef MUTANT
    return old;
#else
    return v;
#endif
}
