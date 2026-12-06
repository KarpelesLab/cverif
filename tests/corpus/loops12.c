/* A table looked up by a linear search when it is ordered and by open addressing
 * otherwise (modelled on MicroPython's `mp_map_lookup`).  The path the induction explores
 * first goes round one of the two loops only; the other loop needs its own path.  The
 * probe position wraps with `%` by a size read from memory: gcc and clang compute it with a
 * division by that size (`udiv` and `mls` where the core has them). */
typedef unsigned int size_t;
typedef struct {
    void *key;
    void *value;
} elem_t;
typedef struct {
    unsigned all_keys_are_qstrs : 1;
    unsigned is_fixed : 1;
    unsigned is_ordered : 1;
    unsigned used : 29;
    size_t alloc;
    elem_t *table;
} map_t;

enum { LOOKUP, ADD_IF_NOT_FOUND, REMOVE_IF_FOUND };

extern size_t hash_of(void *key);
extern int equal(void *a, void *b);
extern void rehash(map_t *map);

#define DELETED ((void *)4)
#define IS_QSTR(k) ((((size_t)(k)) & 7) == 2)

#ifndef MUTANT
#define MUTANT 0
#endif

elem_t *lookup(map_t *map, void *index, int kind) {
    int compare_only_ptrs = map->all_keys_are_qstrs;
    if (compare_only_ptrs && !IS_QSTR(index)) {
        if (kind != ADD_IF_NOT_FOUND) {
            return 0;
        }
        compare_only_ptrs = 0;
    }
    if (map->is_ordered) {
        for (elem_t *e = &map->table[0], *top = &map->table[map->used]; e < top; e++) {
#if MUTANT == 1
            if (e->key == index || (!compare_only_ptrs && e != &map->table[3] && equal(e->key, index))) {
#else
            if (e->key == index || (!compare_only_ptrs && equal(e->key, index))) {
#endif
                return e;
            }
        }
        return 0;
    }
    if (map->alloc == 0) {
        if (kind == ADD_IF_NOT_FOUND) {
            rehash(map);
        } else {
            return 0;
        }
    }
    size_t hash = hash_of(index);
    size_t pos = hash % map->alloc;
    size_t start = pos;
    elem_t *avail = 0;
    for (;;) {
        elem_t *slot = &map->table[pos];
        if (slot->key == 0) {
            if (kind == ADD_IF_NOT_FOUND) {
                map->used += 1;
                if (avail == 0) {
                    avail = slot;
                }
                avail->key = index;
                avail->value = 0;
                if (!IS_QSTR(index)) {
                    map->all_keys_are_qstrs = 0;
                }
                return avail;
            }
            return 0;
#if MUTANT == 2
        } else if (slot->key == DELETED && pos != 5) {
#else
        } else if (slot->key == DELETED) {
#endif
            if (avail == 0) {
                avail = slot;
            }
        } else if (slot->key == index || (!compare_only_ptrs && equal(slot->key, index))) {
            if (kind == REMOVE_IF_FOUND) {
                map->used--;
                slot->key = DELETED;
            }
            return slot;
        }
#if MUTANT == 3
        pos = (pos + 1) % (map->alloc | 1);
#elif MUTANT == 4
        pos = pos + 1 == map->alloc + 7 ? 0 : (pos + 1) % map->alloc;
#else
        pos = (pos + 1) % map->alloc;
#endif
        if (pos == start) {
            if (kind == ADD_IF_NOT_FOUND) {
                if (avail != 0) {
                    map->used++;
                    avail->key = index;
                    avail->value = 0;
                    return avail;
                }
                rehash(map);
                start = pos = hash % map->alloc;
            } else {
                return 0;
            }
        }
    }
}
