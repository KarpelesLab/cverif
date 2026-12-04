/* Loops whose induction failed for want of a cut point or an order of evaluation, not of
   budget: each function is modelled on one of MicroPython's.  Each MUTANT changes one
   function of the binary. */
#include <stddef.h>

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

elem_t *lookup(map_t *map, void *key, int kind);
void *alloc0(size_t n);
void release(void *t, size_t n);

static const unsigned short sizes[] = {
    0, 2, 4, 6, 8, 10, 12, 17, 23, 29, 37, 47, 59, 73, 97, 127, 167,
    223, 293, 389, 521, 691, 919, 1223, 1627, 2161, 3229, 4831, 7243, 10861, 16273, 24407, 36607, 54907,
};

/* The loop of an inline helper that returns from inside it (its head tested at the top in
   the source, at the bottom in the binary). */
static size_t size_at_least(size_t x) {
    for (size_t i = 0; i < sizeof(sizes) / sizeof(sizes[0]); i++) {
        if (sizes[i] >= x) {
#if MUTANT == 2
            return sizes[i] + 1;
#else
            return sizes[i];
#endif
        }
    }
    return (x + x / 2) | 1;
}

/* mp_map_rehash: the value of an element is read before the call that returns where it goes
   or after it, as the binary does (the order of evaluation of `f()->x = y` is open). */
void rehash(map_t *map) {
    size_t old_alloc = map->alloc;
    size_t new_alloc = size_at_least(map->alloc + 1);
    elem_t *old_table = map->table;
    elem_t *new_table = alloc0(sizeof(elem_t) * new_alloc);
    map->alloc = new_alloc;
    map->used = 0;
    map->all_keys_are_qstrs = 1;
    map->table = new_table;
#if MUTANT == 3
    for (size_t i = 0; i <= old_alloc; i++) {
#else
    for (size_t i = 0; i < old_alloc; i++) {
#endif
        if (old_table[i].key != NULL && old_table[i].key != (void *)4) {
#if MUTANT == 1
            lookup(map, old_table[i].key, 1)->value = old_table[i].key;
#else
            lookup(map, old_table[i].key, 1)->value = old_table[i].value;
#endif
        }
    }
    release(old_table, sizeof(elem_t) * old_alloc);
}

/* strchr, strspn and strcspn of MicroPython's libc: clang has `find_char` inline in the two
   others, so their loops nest, and a step from the inner loop resumes the condition
   `*s && find_char(...) != NULL` at the call, with `*s` evaluated before it. */
char *find_char(const char *s, int c) {
    while (*s != '\0' && *s != (char)c) {
        s++;
    }
    return (*s == c) ? (char *)s : 0;
}

size_t span(const char *s, const char *accept) {
    const char *ss = s;
#if MUTANT == 4
    while (*s && find_char(accept, *s + 1) != NULL) {
#else
    while (*s && find_char(accept, *s) != NULL) {
#endif
        ++s;
    }
    return s - ss;
}

size_t cspan(const char *s, const char *reject) {
    const char *ss = s;
#if MUTANT == 5
    while (*s || find_char(reject, *s) == NULL) {
#else
    while (*s && find_char(reject, *s) == NULL) {
#endif
        ++s;
    }
    return s - ss;
}
