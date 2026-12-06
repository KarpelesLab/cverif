/* Pointers formed by adding a count to a pointer into an array (MicroPython's
 * mp_map_lookup walks an ordered table from `&table[0]` to `&table[used]`, `used` a
 * bit-field): the sum is in the array or one past its end (C11 6.5.6p8), so it does not
 * wrap around the end of the address space, which clang's rotated loops rely on.
 *
 * MUTANT=n changes one function of the binary: 1-4 are wrong for a length the table can
 * have; 5 relies on a sum not wrapping where the source adds integers, not a count to a
 * pointer; 6 is wrong only for a count above INT_MAX converted to `int` (a step back). */

typedef unsigned int size_t;
typedef unsigned int uintptr_t;

typedef struct {
    void *key;
    void *value;
} elem_t;

typedef struct {
    size_t all_keys_are_qstrs : 1;
    size_t is_fixed : 1;
    size_t is_ordered : 1;
    size_t used : (8 * sizeof(size_t) - 3);
    size_t alloc;
    elem_t *table;
} map_t;

typedef struct {
    int flags : 3;
    int used : 29;
    elem_t *table;
} smap_t;

typedef struct {
    unsigned short used;
    unsigned short alloc;
    elem_t *table;
} hmap_t;

int equal(void *a, void *b);

#if MUTANT >= 1 && MUTANT <= 4
/* Misses the last element. */
#define LAST_MISSED(e, top) ((e) + 1 < (top))
#else
#define LAST_MISSED(e, top) 1
#endif

/* An unsigned bit-field narrower than int: promoted to int. */
elem_t *lookup(map_t *map, void *key) {
    int only_ptrs = map->all_keys_are_qstrs;
    for (elem_t *e = &map->table[0], *top = &map->table[map->used]; e < top; e++) {
#if MUTANT == 1
        if (LAST_MISSED(e, top) && (e->key == key || (!only_ptrs && equal(e->key, key)))) {
#else
        if (e->key == key || (!only_ptrs && equal(e->key, key))) {
#endif
            return e;
        }
    }
    return 0;
}

/* A signed bit-field. */
elem_t *lookup_signed(smap_t *map, void *key) {
    for (elem_t *e = &map->table[0], *top = &map->table[map->used]; e < top; e++) {
#if MUTANT == 2
        if (LAST_MISSED(e, top) && (e->key == key || equal(e->key, key))) {
#else
        if (e->key == key || equal(e->key, key)) {
#endif
            return e;
        }
    }
    return 0;
}

/* An unsigned short, promoted to int. */
elem_t *lookup_short(hmap_t *map, void *key) {
    for (elem_t *e = &map->table[0], *top = &map->table[map->used]; e < top; e++) {
#if MUTANT == 3
        if (LAST_MISSED(e, top) && (e->key == key || equal(e->key, key))) {
#else
        if (e->key == key || equal(e->key, key)) {
#endif
            return e;
        }
    }
    return 0;
}

/* An int. */
elem_t *lookup_int(elem_t *table, int used, void *key) {
    for (elem_t *e = table, *top = table + used; e < top; e++) {
#if MUTANT == 4
        if (LAST_MISSED(e, top) && e->key == key) {
#else
        if (e->key == key) {
#endif
            return e;
        }
    }
    return 0;
}

/* The pointer one past the end is compared with the start. */
int nonempty_ptr(elem_t *table, int used) {
    return used > 0 && table < table + used;
}

/* The same in integers: nothing stops the sum from wrapping. */
int nonempty_int(elem_t *table, int used) {
#if MUTANT == 5
    return used > 0 && table < table + used;
#else
    return used > 0 && (uintptr_t)table < (uintptr_t)table + 8u * (unsigned)used;
#endif
}

/* `(int)u` is negative for `u` above INT_MAX: a step back. */
char *step(char *p, unsigned u) {
#if MUTANT == 6
    return (int)u < 0 ? p : p + (int)u;
#else
    return p + (int)u;
#endif
}
