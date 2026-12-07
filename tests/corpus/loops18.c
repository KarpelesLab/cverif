/* Loops whose cut points have to be paired with care (modelled on MicroPython's
 * `mp_binary_op` and `dict_update`): a loop over a tuple that may be empty, left from its
 * body by a return, whose test the binary makes at the address it jumps back to (the
 * source's test block goes with it, not the body's first block); an iterable of pairs
 * whose checks the binary may make at the bottom of its loop and at the top; and the
 * `goto` loop of a type's operation that falls back to another operation and to the other
 * operand, where a type without the operation and one whose operation gives nothing go on
 * to the same test (the join goes with the binary's jump back, not one side of the test
 * before it).  A wrong trip count, a missing check, a wrong value at the exit or a wrong
 * step of the `goto` loop must still be found. */
typedef unsigned int size_t;
typedef void *obj_t;

typedef struct {
    size_t len;
    obj_t items[];
} tuple_t;

typedef struct {
    obj_t key;
    obj_t value;
} elem_t;

typedef struct {
    size_t used;
    size_t alloc;
    elem_t *table;
} map_t;

typedef struct {
    unsigned short flags;
    unsigned char slot;
    obj_t (*slots[4])(int op, obj_t lhs, obj_t rhs);
} type_t;

extern const type_t tuple_type;
extern int is_exc(obj_t o);
extern int exc_match(obj_t a, obj_t b);
extern obj_t getiter(obj_t o);
extern obj_t iternext(obj_t it);
extern void raise_value(const char *msg) __attribute__((noreturn));
extern void raise_type(const char *msg) __attribute__((noreturn));
extern obj_t *lookup(map_t *m, obj_t key);
extern const type_t *get_type(obj_t o);

#ifndef MUTANT
#define MUTANT 0
#endif

int match_tuple(obj_t lhs, obj_t rhs) {
    if (is_exc(rhs)) {
        return exc_match(lhs, rhs);
    }
    tuple_t *t = (tuple_t *)rhs;
#if MUTANT == 1
    for (size_t i = 1; i < t->len; i++) {
#else
    for (size_t i = 0; i < t->len; i++) {
#endif
        obj_t r = t->items[i];
        if (!is_exc(r)) {
            raise_type("not an exception");
        }
        if (exc_match(lhs, r)) {
            return 1;
        }
    }
#if MUTANT == 2
    return 2;
#else
    return 0;
#endif
}

void update_pairs(map_t *self, obj_t arg) {
    obj_t iter = getiter(arg);
    obj_t next;
    while ((next = iternext(iter)) != 0) {
        obj_t inner = getiter(next);
        obj_t key = iternext(inner);
        obj_t value = iternext(inner);
        obj_t stop = iternext(inner);
#if MUTANT == 3
        if (key == 0 || stop != 0) {
#else
        if (key == 0 || value == 0 || stop != 0) {
#endif
            raise_value("wrong length");
        }
        *lookup(self, key) = value;
    }
}

obj_t binary_op(int op, obj_t lhs, obj_t rhs) {
    if (op == 7) {
        if (is_exc(rhs)) {
            return exc_match(lhs, rhs) ? (obj_t)30 : (obj_t)14;
        }
        if (((size_t)rhs & 3) == 0 && *(const type_t **)rhs == &tuple_type) {
            tuple_t *t = (tuple_t *)rhs;
            for (size_t i = 0; i < t->len; i++) {
                obj_t r = t->items[i];
                if (!is_exc(r)) {
                    goto unsupported;
                }
                if (exc_match(lhs, r)) {
                    return (obj_t)30;
                }
            }
            return (obj_t)14;
        }
        goto unsupported;
    }
    const type_t *type;
again:
    type = get_type(lhs);
    if (type->slot) {
        obj_t r = type->slots[type->slot](op, lhs, rhs);
        if (r != 0) {
            return r;
        }
    }
#if MUTANT == 4
    if (op >= 9 && op < 21) {
#else
    if (op >= 9 && op <= 21) {
#endif
        op += 13;
        goto again;
    }
    if (op >= 22 && op <= 34) {
        obj_t t = rhs;
        rhs = lhs;
        lhs = t;
#if MUTANT == 5
        op += 12;
#else
        op += 13;
#endif
        goto again;
    }
unsupported:
    raise_type("unsupported");
}
