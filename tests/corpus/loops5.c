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

/* skip_whitespace of MicroPython's lexer: the character is read through the lexer by inline
   helpers, which the binary keeps in a register across the loop and reads again after each
   call that may change it. */
typedef struct {
    int pad[4];
    unsigned chr0;
    unsigned chr1;
    int level;
} lexer_t;

void next_ch(lexer_t *lex);
int is_space(unsigned c);

static int at_end(lexer_t *lex) {
    return lex->chr0 == 0;
}

static int at_newline(lexer_t *lex) {
    return lex->chr0 == '\n';
}

int skip_space(lexer_t *lex, int stop_at_newline) {
    while (!at_end(lex)) {
        if (at_newline(lex)) {
            if (stop_at_newline && lex->level == 0) {
                return 1;
            }
            next_ch(lex);
        } else if (is_space(lex->chr0)) {
#if MUTANT == 6
            next_ch(lex);
            next_ch(lex);
#else
            next_ch(lex);
#endif
        } else if (lex->chr0 == '#') {
            next_ch(lex);
            while (!at_end(lex) && !at_newline(lex)) {
                next_ch(lex);
            }
        } else {
            break;
        }
    }
#if MUTANT == 7
    return lex->level == 0;
#else
    return 0;
#endif
}

/* scope_find_global of MicroPython's compiler: an inline search whose loop gcc -O2 rotates,
   entering it by a jump over the test to the body, after a loop of the caller's own. */
typedef struct {
    unsigned short kind;
    unsigned qst;
} id_t;

typedef struct scope {
    struct scope *parent;
    int pad[3];
    unsigned short id_len;
    id_t *ids;
} scope_t;

static id_t *find_id(scope_t *s, unsigned qst) {
#if MUTANT == 8
    for (size_t i = 0; i <= s->id_len; i++) {
#else
    for (size_t i = 0; i < s->id_len; i++) {
#endif
        if (s->ids[i].qst == qst) {
#if MUTANT == 9
            return &s->ids[i + 1];
#else
            return &s->ids[i];
#endif
        }
    }
    return NULL;
}

id_t *find_global(scope_t *s, unsigned qst) {
#if MUTANT == 10
    while (s->parent != NULL && s->parent->parent != NULL) {
#else
    while (s->parent != NULL) {
#endif
        s = s->parent;
    }
    return find_id(s, qst);
}

/* memcpy of MicroPython's libc: gcc -O2 leaves the word loop at its bottom and goes on to the
   tail, where the source leaves it at its head; that point is a copy of the loop head. */
void *copy_mem(void *dst, const void *src, size_t n) {
    if (!(((size_t)dst) & 3) && !(((size_t)src) & 3)) {
        unsigned *d = dst;
        const unsigned *s = src;
#if MUTANT == 11
        for (size_t i = (n >> 2) + 1; i; i--) {
#else
        for (size_t i = (n >> 2); i; i--) {
#endif
            *d++ = *s++;
        }
        if (n & 2) {
            *(unsigned short *)d = *(const unsigned short *)s;
            d = (unsigned *)((unsigned short *)d + 1);
            s = (const unsigned *)((const unsigned short *)s + 1);
        }
        if (n & 1) {
#if MUTANT == 12
            *((unsigned char *)d) = *((const unsigned char *)s + 1);
#else
            *((unsigned char *)d) = *((const unsigned char *)s);
#endif
        }
    } else {
        unsigned char *d = dst;
        const unsigned char *s = src;
        for (; n; n--) {
            *d++ = *s++;
        }
    }
    return dst;
}

/* mp_unpack_sequence: a callee fills a local through its address, another is handed a buffer
   local of the function, and both loops store backwards through a parameter: the tuple loop
   kept as a pointer that steps down to the array's base (`base + 4 * (n - i)`), the iterator
   loop with its counter in the frame cell the callee filled on the other branch. */
typedef struct {
    const void *type;
} base_t;

typedef struct {
    base_t base;
    void *buf[3];
} iter_buf_t;

extern const base_t tuple_type, list_type;
void get_array(void *seq, size_t *len, void ***items);
void *get_iter(void *seq, iter_buf_t *buf);
void *iter_next(void *it);
void raise_value_error(const char *msg) __attribute__((noreturn));

#define IS_TYPE(o, t) ((((size_t)(o)) & 3) == 0 && ((const base_t *)(o))->type == (t))

void unpack(void *seq_in, size_t num, void **items) {
    size_t seq_len;
    if (IS_TYPE(seq_in, &tuple_type) || IS_TYPE(seq_in, &list_type)) {
        void **seq_items;
        get_array(seq_in, &seq_len, &seq_items);
        if (seq_len < num) {
            goto too_short;
        } else if (seq_len > num) {
            goto too_long;
        }
        for (size_t i = 0; i < num; i++) {
#if MUTANT == 13
            items[i] = seq_items[i];
#elif MUTANT == 14
            items[i] = seq_items[num - i - (i == 5)];
#else
            items[i] = seq_items[num - 1 - i];
#endif
        }
    } else {
        iter_buf_t iter_buf;
        void *iterable = get_iter(seq_in, &iter_buf);
        for (seq_len = 0; seq_len < num; seq_len++) {
            void *el = iter_next(iterable);
            if (el == NULL) {
                goto too_short;
            }
#if MUTANT == 15
            items[seq_len] = el;
#else
            items[num - 1 - seq_len] = el;
#endif
        }
        if (iter_next(iterable) != NULL) {
            goto too_long;
        }
    }
    return;

too_short:
    raise_value_error("short");
too_long:
    raise_value_error("long");
}

/* gc_free: a table of two-bit entries, four to a byte, freed from a block on while the next
   is a tail.  gcc -O2 keeps the byte it tested for the next block in a register and clears
   the entry in it, where the source reads the table again: the register holds
   `table[block / 4]`, which the binary computes as `x >> 6` from the pointer. */
typedef struct {
    unsigned char *alloc_table;
    size_t last_free;
    unsigned char *pool;
} heap_t;

extern heap_t heap;

#define KIND(b) ((heap.alloc_table[(b) / 4] >> (2 * ((b) & 3))) & 3)

void heap_free(void *ptr) {
    if (ptr == NULL) {
        return;
    }
    size_t block = ((unsigned char *)ptr - heap.pool) / (4 * sizeof(void *));
    if (block / 4 < heap.last_free) {
        heap.last_free = block / 4;
    }
    do {
#if MUTANT == 16
        heap.alloc_table[block / 4] &= ~(1 << (2 * (block & 3)));
#else
        heap.alloc_table[block / 4] &= ~(3 << (2 * (block & 3)));
#endif
        block += 1;
#if MUTANT == 17
    } while (KIND(block) == 2 && block != 9);
#else
    } while (KIND(block) == 2);
#endif
}

/* mp_obj_str_binary_op's `in`: the value of a helper with a loop that the binary has inline
   is the argument of another inline call (`as_bool(find_bytes(...) != NULL)`), and an error
   path before it passes a string literal through a chain of string comparisons
   (MP_ERROR_TEXT), whose loops are not where a cut point belongs. */
void raise_msg(const char *msg);

static int text_cmp(const char *a, const char *b) {
    while (*a != '\0' && *a == *b) {
        a++;
        b++;
    }
    return (unsigned char)*a - (unsigned char)*b;
}

#define MATCH(s, r) if (text_cmp(msg, s) == 0) { return r; } else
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

static void bad_operand(void) {
    raise_msg(error_text("f7"));
}

int compare(const void *a, const void *b, size_t n);

static const unsigned char *find_bytes(const unsigned char *h, size_t hlen, const unsigned char *n, size_t nlen) {
    if (hlen >= nlen) {
        for (size_t i = 0;; i++) {
            if (compare(h + i, n, nlen) == 0) {
                return h + i;
            }
#if MUTANT == 18
            if (i + 1 == hlen - nlen) {
#else
            if (i == hlen - nlen) {
#endif
                break;
            }
        }
    }
    return NULL;
}

static inline int as_bool(int x) {
#if MUTANT == 20
    return x ? 30 : 15;
#else
    return x ? 30 : 14;
#endif
}

int contains(const unsigned char *h, size_t hlen, const unsigned char *n, size_t nlen) {
    if (n == NULL) {
        bad_operand();
    }
#if MUTANT == 19
    return as_bool(find_bytes(h, hlen, n, nlen) == NULL);
#else
    return as_bool(find_bytes(h, hlen, n, nlen) != NULL);
#endif
}

/* mp_print_mp_int's `len += mp_print_strn(...)`: a helper with a loop that the binary has
   inline, whose value is added to a local whose address is never taken. */
static inline __attribute__((always_inline)) int span_to(const char *s, int n) {
    int k = 0;
#if MUTANT == 22
    while (k + 1 < n && s[k] != 0) {
#else
    while (k < n && s[k] != 0) {
#endif
        k++;
    }
    return k;
}

int total_span(const char *a, int na, const char *b, int nb) {
    int len = 0;
    len += span_to(a, na);
#if MUTANT == 21
    len -= span_to(b, nb);
#else
    len += span_to(b, nb);
#endif
    return len;
}
