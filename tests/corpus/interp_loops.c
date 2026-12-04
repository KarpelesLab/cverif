/* Shapes of an interpreter whose machine code the proof needs one more fact or rule for:
 * a rotated loop that tests a tag before its head where the source tests it after, a loop
 * bound halved as a shift.
 *
 * -DMUTANT=n changes one function; see tests/interp_loops.rs. */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifndef MUTANT
#define MUTANT 0
#endif

typedef struct type type_t;
typedef struct {
    const type_t *type;
} base_t;
struct type {
    base_t base;
    uint16_t flags;
    uint16_t name;
    uint8_t slot_make_new;
    uint8_t slot_print;
    uint8_t slot_index_parent;
    uint8_t slot_locals;
    const void *slots[];
};
extern const type_t type_type;

typedef struct {
    base_t base;
    size_t alloc;
    size_t len;
    void **items;
} list_t;

static inline bool is_obj(const void *o) {
#if MUTANT == 1
    return ((uintptr_t)o & 1) == 0;
#else
    return ((uintptr_t)o & 3) == 0;
#endif
}

/* Walks the chain of base classes: the compiler rotates the loop and tests the next object's
 * tag at the bottom, before it gets back to the head. */
bool e_is_subclass(const void *object, const void *classinfo) {
    for (;;) {
        if (object == classinfo) {
            return true;
        }
        if (!(is_obj(object) && ((const base_t *)object)->type == &type_type)) {
            return false;
        }
        const type_t *self = object;
        if (!self->slot_index_parent) {
            return false;
        }
        object = self->slots[self->slot_index_parent - 1];
    }
}

/* Reverses a list in place: the bound `len / 2` is a shift in the binary, which is the same
 * only because the code knows `len` is not negative on the way into the loop. */
void *e_reverse(void *self_in) {
    list_t *self = self_in;
    int len = self->len;
#if MUTANT == 2
    for (int i = 0; i < len / 2 + 1; i++) {
#else
    for (int i = 0; i < len / 2; i++) {
#endif
        void *a = self->items[i];
        self->items[i] = self->items[len - i - 1];
        self->items[len - i - 1] = a;
    }
    return NULL;
}

typedef struct {
    void *data;
    void (*print_strn)(void *data, const char *str, size_t len);
} print_t;
static const char pad_spaces[] = "                ";
static const char pad_zeroes[] = "0000000000000000";

/* Pads with a string of fill characters, or with the fill character itself, by address: the
 * pointer the loop hands to the callee is the address of a parameter (passed on the stack) on
 * one way into it. */
int e_pad(const print_t *print, const char *str, size_t len, unsigned flags, char fill, int width) {
    (void)flags;
    int pad = width - (int)len;
    int pad_size;
    const char *pad_chars;
    if (!fill || fill == ' ') {
        pad_chars = pad_spaces;
        pad_size = sizeof(pad_spaces) - 1;
    } else if (fill == '0') {
        pad_chars = pad_zeroes;
        pad_size = sizeof(pad_zeroes) - 1;
    } else {
        pad_chars = &fill;
#if MUTANT == 3
        pad_size = 2;
#else
        pad_size = 1;
#endif
    }
    int total = 0;
    if (pad > 0) {
        total += pad;
        while (pad > 0) {
            int p = pad;
            if (p > pad_size) {
                p = pad_size;
            }
            print->print_strn(print->data, pad_chars, p);
            pad -= p;
        }
    }
    if (len) {
        print->print_strn(print->data, str, len);
        total += len;
    }
    return total;
}

/* Multiplication overflow checked by division (CERT INT32-C): code without a signed divide
 * divides the magnitudes and negates, `INT_MIN / x` as `-(0x80000000 / x)` for x > 0. */
bool e_mul_overflow(int x, int y, int *res) {
    if (x > 0) {
        if (y > 0) {
            if (x > (INT32_MAX / y)) {
                return true;
            }
        } else {
#if MUTANT == 4
            if (y < (INT32_MIN / x) + 1) {
#else
            if (y < (INT32_MIN / x)) {
#endif
                return true;
            }
        }
    } else {
        if (y > 0) {
            if (x < (INT32_MIN / y)) {
                return true;
            }
        } else {
            if (x != 0 && y < (INT32_MAX / x)) {
                return true;
            }
        }
    }
    *res = x * y;
    return false;
}

typedef struct pool {
    const struct pool *prev;
    unsigned total_prev_len : 31;
    unsigned sorted : 1;
    unsigned alloc, len;
    unsigned char *lengths;
} pool_t;
struct state {
    int pad[8];
    const pool_t *last_pool;
} e_state;

/* Finds the pool of a string number: the binary's loop head holds the address of the cell with
 * the pool and loads it after the head. */
unsigned e_pool_len(unsigned q) {
    const pool_t *pool = e_state.last_pool;
    while (q < pool->total_prev_len) {
        pool = pool->prev;
    }
#if MUTANT == 5
    q -= pool->total_prev_len + 1;
#else
    q -= pool->total_prev_len;
#endif
    return pool->lengths[q];
}

extern void e_append(list_t *l, void *o);

/* Inserts into a list: the index is clamped on the way into the loop, and kept scaled to a byte
 * offset across the call. */
void *e_insert(list_t *self, int idx, void *obj) {
    int index = idx >> 1;
    if (index < 0) {
        index += self->len;
    }
    if (index < 0) {
        index = 0;
    }
    if ((unsigned)index > self->len) {
        index = self->len;
    }
    e_append(self, NULL);
#if MUTANT == 6
    for (int i = self->len - 1; i >= index; i--) {
#else
    for (int i = self->len - 1; i > index; i--) {
#endif
        self->items[i] = self->items[i - 1];
    }
    self->items[index] = obj;
    return NULL;
}

extern void e_node(void *c, unsigned n);
extern void e_binop(void *c, int op);

/* Compiles a chain of binary operators: the bound `i + 1 < num` is compared unsigned in the
 * binary, the same only because `i` is not negative. */
void e_term(void *comp, const unsigned *nodes, unsigned kind_num) {
    int num = kind_num >> 8;
    e_node(comp, nodes[0]);
    for (int i = 1; i + 1 < num; i += 2) {
        e_node(comp, nodes[i + 1]);
#if MUTANT == 7
        e_binop(comp, (int)(nodes[i] >> 4) - 34);
#else
        e_binop(comp, (int)(nodes[i] >> 4) - 33);
#endif
    }
}

extern const type_t *e_get_type(const void *o);

/* Casts to a base class: the subclass walk inlined after a test of `t == classinfo` that the
 * caller already made, so the binary enters the rotated loop at its tag test by a forward jump
 * (no path that leaves at once goes round it twice). */
const void *e_cast(const void *self, const void *classinfo) {
    const type_t *t = e_get_type(self);
    if ((const void *)t == classinfo) {
        return self;
    }
    if (!e_is_subclass(t, classinfo)) {
        return NULL;
    }
#if MUTANT == 8
    return ((const void *const *)self)[2];
#else
    return ((const void *const *)self)[1];
#endif
}

typedef struct hnode {
    struct hnode *child, *child_last, *next;
} hnode_t;
#define RIGHTMOST(n) (((uintptr_t)(n)) & 1)
#define PARENT(n) ((hnode_t *)(((uintptr_t)(n)) & ~(uintptr_t)1))
extern hnode_t *e_pairing(hnode_t *child);

/* Deletes a node of a pairing heap: two loops, the binary enters each at its test, and no
 * whole path through both is found within the budget (the cut points come from path
 * prefixes, the second one's past the first loop). */
hnode_t *e_heap_delete(hnode_t *heap, hnode_t *nd) {
    if (nd == heap) {
        hnode_t *child = heap->child;
        nd->child = NULL;
        return e_pairing(child);
    }
    if (nd->next == NULL) {
        return heap;
    }
    hnode_t *parent = nd;
    while (!RIGHTMOST(parent->next)) {
        parent = parent->next;
    }
    parent = PARENT(parent->next);
    hnode_t *next;
    if (nd == parent->child && nd->child == NULL) {
        parent->child = RIGHTMOST(nd->next) ? NULL : nd->next;
        nd->next = NULL;
        return heap;
    } else if (nd == parent->child) {
        hnode_t *child = nd->child;
        next = nd->next;
        nd->child = NULL;
        nd->next = NULL;
        nd = e_pairing(child);
        parent->child = nd;
    } else {
        hnode_t *n = parent->child;
        while (nd != n->next) {
            n = n->next;
        }
        hnode_t *child = nd->child;
        next = nd->next;
        nd->child = NULL;
        nd->next = NULL;
        nd = e_pairing(child);
        if (nd == NULL) {
            nd = n;
        } else {
            n->next = nd;
        }
    }
    nd->next = next;
#if MUTANT == 9
    if (!RIGHTMOST(next)) {
#else
    if (RIGHTMOST(next)) {
#endif
        parent->child_last = nd;
    }
    return heap;
}
