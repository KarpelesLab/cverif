/* Loops over memory whose relation needs the value of an expression the source reads from
   memory at every iteration (`tests/loops11.rs`), and MP_ERROR_TEXT's chain of comparisons
   with string literals inside a loop of a callee the binary has inline.  Each function is
   modelled on one of MicroPython's.  Built for a hosted implementation: the compilers fold
   `strcmp` of two literals. */
#include <stddef.h>
#include <stdint.h>

typedef struct {
    const void *type;
    size_t alloc;
    size_t len;
    void **items;
} list_t;

list_t *new_list(void);
void list_append(list_t *l, void *x);
void *iter_next(void *it);
void raise_msg(const char *msg) __attribute__((noreturn));

int strcmp(const char *a, const char *b) {
    while (*a != '\0' && *a == *b) {
        a++;
        b++;
    }
    return (unsigned char)*a - (unsigned char)*b;
}

#define MATCH(s, r) if (strcmp(msg, s) == 0) { return r; } else
static inline __attribute__((always_inline)) const char *error_text(const char *msg) {
    MATCH("e0", "\x80") MATCH("e1", "\x81") MATCH("e2", "\x82") MATCH("e3", "\x83")
    MATCH("e4", "\x84") MATCH("e5", "\x85") MATCH("e6", "\x86") MATCH("e7", "\x87")
    MATCH("e8", "\x88") MATCH("e9", "\x89") MATCH("ea", "\x8a") MATCH("eb", "\x8b")
    MATCH("ec", "\x8c") MATCH("ed", "\x8d") MATCH("ee", "\x8e") MATCH("ef", "\x8f")
    MATCH("f0", "\x90") MATCH("f1", "\x91") MATCH("f2", "\x92") MATCH("f3", "\x93")
    MATCH("f4", "\x94") MATCH("f5", "\x95") MATCH("f6", "\x96") MATCH("f7", "\x97")
    MATCH("f8", "\x98") MATCH("f9", "\x99")
    return msg;
}

/* mp_unpack_ex's generic iterable: the right part of the items, stored from the end, read
   from the list at an index the source computes from `rest->len`, which it reads again at
   every iteration; the binary reads it once (its stores cannot change it) and keeps
   `items + rest->len` or `4 * (rest->len - num_right + i)` in a register. */
void unpack_rest(void *it, size_t num_right, void **items) {
    list_t *rest = new_list();
    void *item;
    while ((item = iter_next(it)) != NULL) {
        list_append(rest, item);
    }
    if (rest->len < num_right) {
        raise_msg(error_text("e4"));
    }
    items[num_right] = rest;
    for (size_t i = 0; i < num_right; i++) {
#if MUTANT == 1
        items[num_right - i] = rest->items[rest->len - num_right + i];
#elif MUTANT == 2
        items[num_right - 1 - i] = rest->items[rest->len - num_right + i + 1];
#else
        items[num_right - 1 - i] = rest->items[rest->len - num_right + i];
#endif
    }
#if MUTANT == 3
    rest->len = rest->len - num_right + 1;
#else
    rest->len = rest->len - num_right;
#endif
}

/* mp_obj_new_type's check of its bases, inline in its caller: the error text of a raise
   inside the loop is the value of the chain of comparisons with string literals, which the
   compiler folds, even where the source compares the callee's calls as calls. */
struct obj {
    const struct obj *type;
    unsigned flags;
};
extern const struct obj type_type;

static unsigned base_flags(const struct obj *const *items, size_t n) {
    unsigned flags = 0;
    for (size_t i = 0; i < n; i++) {
        if (items[i]->type != &type_type) {
#if MUTANT == 4
            raise_msg(error_text("f2"));
#else
            raise_msg(error_text("f3"));
#endif
        }
        flags |= items[i]->flags;
    }
    return flags;
}

unsigned (*const base_flags_hook)(const struct obj *const *, size_t) = base_flags;

unsigned new_type(const struct obj *const *items, size_t n, unsigned extra) {
    if (n == 0) {
        raise_msg(error_text("e9"));
    }
    unsigned flags = base_flags(items, n);
    return flags | extra;
}

#include <stdint.h>
typedef uintptr_t pnode_t;
/* push_result_rule: the arguments of a rule popped from the result stack into the node,
   from its last one down.  The binary keeps `parser->top - 1` and `parser->top - i - 1`
   (where the loop ends) in registers, storing the top back at every iteration (a node is
   of the type of the top, so a store to it may change the top), where the source reads
   `parser->top` again at every pop. */
typedef struct {
    const char *src;
    size_t rule_top;
    void *rules;
    size_t alloc;
    size_t top;
    pnode_t *stack;
} parser_t;

typedef struct {
    size_t line;
    size_t kind;
    pnode_t nodes[];
} node_t;

void *parser_alloc(parser_t *parser, size_t num_bytes);
void push_node(parser_t *parser, pnode_t pn);

static pnode_t pop_result(parser_t *parser) {
#if MUTANT == 5
    parser->top -= 1;
    return parser->stack[parser->top - 1];
#else
    return parser->stack[--parser->top];
#endif
}

void push_rule(parser_t *parser, size_t line, unsigned char rule, size_t num_args) {
    node_t *pn = parser_alloc(parser, sizeof(node_t) + sizeof(void *) * num_args);
    pn->line = line;
    pn->kind = rule | (num_args << 8);
#if MUTANT == 7
    for (size_t i = num_args; i > 1; i--) {
#else
    for (size_t i = num_args; i > 0; i--) {
#endif
#if MUTANT == 6
        pn->nodes[num_args - i] = pop_result(parser);
#else
        pn->nodes[i - 1] = pop_result(parser);
#endif
    }
    push_node(parser, (pnode_t)pn);
}

/* dict_popitem: the map's flags and count share a word, which the binary reads once before
   the loop of `dict_next` (inline) and writes back after it with the count less one, the
   flag it tested before the loop known clear.  The step needs that test, a condition on the
   memory a parameter points to as it was at entry. */
typedef struct {
    void *key;
    void *value;
} elem_t;

typedef struct {
    size_t keys_are_names : 1;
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

#define SENTINEL ((void *)4)

void raise_fixed(void) __attribute__((noreturn));
void raise_empty(void) __attribute__((noreturn));
void *new_tuple(size_t n, void **items);

static elem_t *dict_next(dict_t *dict, size_t *cur) {
    size_t max = dict->map.alloc;
    map_t *map = &dict->map;
    size_t i = *cur;
    for (; i < max; i++) {
        if (map->table[i].key != NULL && map->table[i].key != SENTINEL) {
            *cur = i + 1;
            return &map->table[i];
        }
    }
    return NULL;
}

void *popitem(dict_t *self) {
#if MUTANT == 10
    if (self->map.is_ordered) {
#else
    if (self->map.is_fixed) {
#endif
        raise_fixed();
    }
    if (self->map.used == 0) {
        raise_empty();
    }
    size_t cur = 0;
    elem_t *next = dict_next(self, &cur);
#if MUTANT == 8
    self->map.used -= 2;
#else
    self->map.used--;
#endif
    void *items[] = {next->key, next->value};
#if MUTANT == 9
    next->key = NULL;
#else
    next->key = SENTINEL;
#endif
    next->value = NULL;
    return new_tuple(2, items);
}
