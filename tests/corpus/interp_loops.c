/* Loops of an interpreter whose machine code the proof by induction needs one more fact for:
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
