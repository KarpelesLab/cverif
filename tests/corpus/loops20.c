/* A dictionary updated from another (modelled on MicroPython's `dict_update`): the other's
 * filled slots found by a scan the compilers split into a skipping loop inside the loop of
 * the updates, each stored with `lookup(...)->value = elem->value`, then the keyword
 * arguments the same way.  gcc reads `elem->value` after the call; C allows either order
 * (the call is indeterminately sequenced with the read).  Where the call's result may be
 * `elem` itself, the two orders store different values, and the next scan's test then goes
 * one way in one and the other way in the other: the order shows in a step of the loop as a
 * binary that leaves the function where the source goes round again. */
#include <stddef.h>
typedef void *obj_t;
typedef struct {
    obj_t key;
    obj_t value;
} elem_t;
typedef struct {
    size_t all_keys_are_qstrs : 1;
    size_t is_fixed : 1;
    size_t is_ordered : 1;
    size_t used : 29;
    size_t alloc;
    elem_t *table;
} map_t;
typedef struct {
    const void *type;
    map_t map;
} dict_t;

extern elem_t *lookup(map_t *m, obj_t k, int kind);
extern void raise_type(void) __attribute__((noreturn));
extern int is_dict(obj_t o);

#ifndef MUTANT
#define MUTANT 0
#endif

static int slot_is_filled(const map_t *map, size_t pos) {
#if MUTANT == 4
    return map->table[pos].key != NULL;
#else
    return map->table[pos].key != NULL && map->table[pos].key != (obj_t)4;
#endif
}

static elem_t *iter_next(dict_t *dict, size_t *cur) {
    size_t max = dict->map.alloc;
    map_t *map = &dict->map;
    for (size_t i = *cur; i < max; i++) {
        if (slot_is_filled(map, i)) {
            *cur = i + 1;
            return &map->table[i];
        }
    }
    return NULL;
}

obj_t dict_update(size_t n_args, const obj_t *args, map_t *kwargs) {
    dict_t *self = args[0];
    if (self->map.is_fixed) {
        raise_type();
    }
    if (n_args == 2 && is_dict(args[1]) && args[1] != args[0]) {
        size_t cur = 0;
        elem_t *elem;
        while ((elem = iter_next((dict_t *)args[1], &cur)) != NULL) {
#if MUTANT == 1
            lookup(&self->map, elem->key, 1)->value = elem->key;
#elif MUTANT == 2
            lookup(&self->map, elem->key, 0)->value = elem->value;
#elif MUTANT == 3
            lookup(&self->map, elem->key, 1)->value = elem[cur & 1].value;
#elif MUTANT == 5
            {
                /* (the value read after the call, but through the table read again) */
                elem_t *e = lookup(&self->map, elem->key, 1);
                e->value = ((dict_t *)args[1])->map.table[cur - 1].value;
            }
#else
            lookup(&self->map, elem->key, 1)->value = elem->value;
#endif
        }
    }
    for (size_t i = 0; i < kwargs->alloc; i++) {
        if (slot_is_filled(kwargs, i)) {
            lookup(&self->map, kwargs->table[i].key, 1)->value = kwargs->table[i].value;
        }
    }
    return (obj_t)6;
}
