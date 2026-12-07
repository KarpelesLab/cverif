/* One loop of the source that the binary makes into two (modelled on MicroPython's
 * `dict_update` and `mp_map_lookup`).
 *
 * `update_from` walks a hash table's slots through an inlined iterator whose `for` skips
 * the empty ones: gcc -O2 makes a small loop of the skipping, inside the loop that calls
 * `lookup` for a slot found, and that small loop avoids the big one's head.  The source's
 * loop is paired with the head of the small loop, which every iteration of the binary
 * passes.  `find_ordered` searches an array either by pointer or by calling `obj_equal`,
 * as a flag decided before the loop says: gcc makes a loop of each, entered by the value
 * of the flag.  A wrong skip test, a wrong side of the flag or a wrong bound must still be
 * found. */
typedef unsigned int size_t;
typedef void *obj_t;
#include <stdbool.h>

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

extern const int str_type;
extern elem_t *lookup(map_t *m, obj_t k, int kind);
extern void raise_fixed(void) __attribute__((noreturn));
extern int is_dict(obj_t o);
extern bool obj_equal(obj_t a, obj_t b);
extern obj_t getiter(obj_t o);
extern obj_t iternext(obj_t it);
extern void raise_length(void) __attribute__((noreturn));

static inline bool slot_is_filled(const map_t *map, size_t pos) {
#if MUTANT == 1
    return map->table[pos].key != 0;
#else
    return map->table[pos].key != 0 && map->table[pos].key != (obj_t)4;
#endif
}

static elem_t *iter_next(dict_t *dict, size_t *cur) {
    size_t max = dict->map.alloc;
    map_t *map = &dict->map;
    size_t i = *cur;
#if MUTANT == 2
    for (; i + 1 < max; i++) {
#else
    for (; i < max; i++) {
#endif
        if (slot_is_filled(map, i)) {
            *cur = i + 1;
            return &(map->table[i]);
        }
    }
    return 0;
}

obj_t update_from(size_t n_args, const obj_t *args) {
    dict_t *self = args[0];
    if (self->map.is_fixed) {
        raise_fixed();
    }
    if (n_args == 2) {
        if (is_dict(args[1])) {
            if (args[1] != args[0]) {
                size_t cur = 0;
                elem_t *elem = 0;
                while ((elem = iter_next((dict_t *)args[1], &cur)) != 0) {
                    elem_t *e = lookup(&self->map, elem->key, 1);
                    e->value = elem->value;
                }
            }
        } else {
            // (a loop of pairs besides, so that no path through the whole function goes
            // round the first loop: its cut point comes from a path prefix)
            obj_t iter = getiter(args[1]);
            obj_t next;
            while ((next = iternext(iter)) != (obj_t)8) {
                obj_t inner = getiter(next);
                obj_t key = iternext(inner);
                obj_t value = iternext(inner);
                if (key == (obj_t)8 || value == (obj_t)8 || iternext(inner) != (obj_t)8) {
                    raise_length();
                }
                lookup(&self->map, key, 1)->value = value;
            }
        }
    }
    return (obj_t)6;
}

static inline bool is_qstr(obj_t o) {
    return ((size_t)o & 7) == 2;
}

static inline bool is_str(obj_t o) {
    return ((size_t)o & 3) == 0 && *(const void **)o == &str_type;
}

elem_t *find_ordered(map_t *map, obj_t index, int kind) {
    bool compare_only_ptrs = map->all_keys_are_qstrs;
    if (compare_only_ptrs) {
        if (is_qstr(index)) {
        } else if (is_str(index)) {
            compare_only_ptrs = 0;
        } else if (kind != 1) {
            return 0;
        }
    }
    if (map->is_ordered) {
        for (elem_t *elem = &map->table[0], *top = &map->table[map->used]; elem < top; elem++) {
#if MUTANT == 3
            if (elem->key == index || (compare_only_ptrs && obj_equal(elem->key, index))) {
#else
            if (elem->key == index || (!compare_only_ptrs && obj_equal(elem->key, index))) {
#endif
                return elem;
            }
        }
    }
    return 0;
}
