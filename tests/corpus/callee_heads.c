/* Loops in the test of a loop: a call of a helper whose loop the binary has inline, which the
   compiler merges with the loop around it, the head of the two being the helper's.  Each
   function is modelled on one of MicroPython's; each MUTANT changes one function of the
   binary. */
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

/* dict_print and dict_binary_op: the test of the loop calls a helper whose loop the binary
   has inline, and the compiler makes one loop of the two, whose head is the helper's. */
typedef struct {
    const void *type;
    map_t map;
} dict_t;

void print_str(void *print, const char *s);
void print_obj(void *print, void *o, int kind);
int equal(void *a, void *b);

static inline _Bool slot_filled(const map_t *map, size_t pos) {
#if MUTANT == 1
    return map->table[pos].key != NULL;
#else
    return map->table[pos].key != NULL && map->table[pos].key != (void *)4;
#endif
}

static elem_t *dict_next(dict_t *dict, size_t *cur) {
    size_t max = dict->map.alloc;
    map_t *map = &dict->map;
    size_t i = *cur;
    for (; i < max; i++) {
        if (slot_filled(map, i)) {
            *cur = i + 1;
            return &(map->table[i]);
        }
    }
    return NULL;
}

void dict_show(void *print, void *self_in, int kind) {
    dict_t *self = self_in;
    _Bool first = 1;
    kind = 1;
    print_str(print, "{");
    size_t cur = 0;
    elem_t *next = NULL;
    while ((next = dict_next(self, &cur)) != NULL) {
#if MUTANT == 2
        if (first) {
#else
        if (!first) {
#endif
            print_str(print, ", ");
        }
        first = 0;
        print_obj(print, next->key, kind);
        print_str(print, ": ");
        print_obj(print, next->value, kind);
    }
    print_str(print, "}");
}

int dict_same(dict_t *o, dict_t *rhs) {
    if (o->map.used != rhs->map.used) {
        return 14;
    }
    size_t cur = 0;
    elem_t *next = NULL;
    while ((next = dict_next(o, &cur)) != NULL) {
        elem_t *elem = lookup(&rhs->map, next->key, 0);
#if MUTANT == 3
        if (elem == NULL || !equal(next->key, elem->value)) {
#else
        if (elem == NULL || !equal(next->value, elem->value)) {
#endif
            return 14;
        }
    }
    return 30;
}

/* strstr of MicroPython's C library: the search loop's test calls strchr, whose loop clang
   merges with it, and strncmp's loop counts an index up where the source counts the length
   down. */
size_t strlen(const char *str) {
    int len = 0;
    for (const char *s = str; *s; s++) {
        len += 1;
    }
    return len;
}

char *strchr(const char *s, int c) {
    while (*s != '\0' && *s != (char)c) {
        s++;
    }
#if MUTANT == 4
    return (*s == c) ? (char *)s + 1 : 0;
#else
    return (*s == c) ? (char *)s : 0;
#endif
}

int strncmp(const char *s1, const char *s2, size_t n) {
    while (n > 0 && *s1 && *s2) {
        char c1 = *s1++;
        char c2 = *s2++;
        n--;
        if (c1 < c2) {
            return -1;
        } else if (c1 > c2) {
            return 1;
        }
    }
    if (n == 0) {
        return 0;
    } else if (*s2) {
        return -1;
    } else if (*s1) {
        return 1;
    } else {
        return 0;
    }
}

char *strstr(const char *haystack, const char *needle) {
    size_t needlelen;
    if (*needle == '\0') {
        return (char *)haystack;
    }
    needlelen = strlen(needle);
#if MUTANT == 5
    needlelen--;
#endif
    for (; (haystack = strchr(haystack, *needle)) != 0; haystack++) {
        if (strncmp(haystack, needle, needlelen) == 0) {
            return (char *)haystack;
        }
    }
    return 0;
}
