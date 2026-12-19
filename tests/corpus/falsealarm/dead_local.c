/* A local that callees were lent, after its lifetime ended (issue #190, reduced from
   nanopb's pb_encode). */
typedef struct ext ext_t;
struct ext_type {
    _Bool (*encode)(void *, const ext_t *);
    const void *arg;
};
struct ext {
    const struct ext_type *type;
    void *dest;
    ext_t *next;
    _Bool found;
};
struct iter {
    const void *desc;
    void *message;
    unsigned short index, tag;
    unsigned char type;
    void *data;
    void *size;
};
struct pair {
    int x, y;
};
_Bool iter_begin(struct iter *, const void *, const void *);
_Bool iter_begin_ext(struct iter *, const ext_t *);
_Bool iter_next(struct iter *);
_Bool encode_field(void *, struct iter *);
void fill(void *);
int *get(void);

/* `iter` lives for one call: the binary keeps one place for it, which still holds what
   the callees of the round before wrote when the next element of the list is read. */
static _Bool default_ext(void *s, const ext_t *e) {
    struct iter iter;
    if (!iter_begin_ext(&iter, e))
        return 0;
    return encode_field(s, &iter);
}
static _Bool encode_ext(void *s, const struct iter *f) {
    const ext_t *e = *(const ext_t *const *)f->data;
    while (e) {
        _Bool ok;
        if (e->type->encode)
            ok = e->type->encode(s, e);
        else
            ok = default_ext(s, e);
        if (!ok)
            return 0;
#if MUTANT == 1
        e = e->dest;
#else
        e = e->next;
#endif
    }
    return 1;
}
_Bool encode(void *s, const void *fields, const void *src) {
    struct iter iter;
    if (!iter_begin(&iter, fields, src))
        return 1;
    do {
        if ((iter.type & 15) == 10) {
            if (!encode_ext(s, &iter))
                return 0;
        } else if (!encode_field(s, &iter)) {
            return 0;
        }
    } while (iter_next(&iter));
    return 1;
}

/* A local that lives now may have the place of a dead one: a pointer obtained since may
   point into it, and the store through it changes what the local holds. */
int reused(void) {
    {
        struct iter a;
        fill(&a);
    }
    struct pair b;
    fill(&b);
    int *q = get();
#if MUTANT == 2
    int kept = b.x;
    *q = 5;
    return kept;
#else
    *q = 5;
    return b.x;
#endif
}
