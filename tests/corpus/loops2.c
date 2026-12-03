/* Loop shapes of real firmware (an interpreter: parser, lexer, containers, formatting) that
 * the first loop corpus does not have: loops around calls, loops over objects other code
 * allocated, sentinel and pointer-chasing loops, loops that leave from the middle.
 *
 * -DMUTANT=n changes one function; see tests/loops2.rs. */
#include <stddef.h>
#include <stdint.h>

#ifndef MUTANT
#define MUTANT 0
#endif

typedef struct obj {
    const void *type;
    size_t alloc;
    size_t len;
    void **items;
} obj_t;

typedef struct node {
    struct node *next;
    int key;
    int val;
} node_t;

extern obj_t *ext_new(size_t n);
extern int ext_pred(void *item);
extern void ext_visit(void *item);
extern void ext_put(int c);
extern void *ext_next(void *it);
extern int ext_cmp(const void *a, const void *b, size_t n);
extern void ext_fill(uint8_t *buf, size_t n);
extern unsigned ext_get(void);

/* ---- a loop that fills an object another function returned ---- */

void *q_new_list(size_t n, void **items) {
    obj_t *o = ext_new(n);
    if (items != NULL) {
#if MUTANT == 1
        for (size_t i = 1; i < n; i++) {
#else
        for (size_t i = 0; i < n; i++) {
#endif
            o->items[i] = items[i];
        }
    }
    return o;
}

/* ---- a call per element ---- */

void q_each(void **items, size_t n) {
    for (size_t i = 0; i < n; i++) {
#if MUTANT == 2
        ext_visit(items[i + 1]);
#else
        ext_visit(items[i]);
#endif
    }
}

/* ---- a call per element, leaving from the middle ---- */

int q_all(void **items, size_t n) {
    for (size_t i = 0; i < n; i++) {
#if MUTANT == 3
        if (ext_pred(items[i])) {
#else
        if (!ext_pred(items[i])) {
#endif
            return 0;
        }
    }
    return 1;
}

/* ---- an iterator protocol: the callee decides when the loop ends ---- */

int q_count(void *it) {
    int n = 0;
    void *item;
    while ((item = ext_next(it)) != NULL) {
#if MUTANT == 4
        if (ext_pred(item) || n == 5) {
#else
        if (ext_pred(item)) {
#endif
            n++;
        }
    }
    return n;
}

/* ---- sum of call results ---- */

unsigned q_sum(void **items, size_t n) {
    unsigned s = 0;
#if MUTANT == 5
    for (size_t i = 0; i + 1 < n; i++) {
#else
    for (size_t i = 0; i < n; i++) {
#endif
        s += (unsigned)ext_pred(items[i]);
    }
    return s;
}

/* ---- sentinel loops over bytes ---- */

const char *q_skip_spaces(const char *s) {
#if MUTANT == 6
    while (*s == ' ' || *s == '\n') {
#else
    while (*s == ' ' || *s == '\t') {
#endif
        s++;
    }
    return s;
}

size_t q_strlen(const char *s) {
    const char *p = s;
    while (*p) {
        p++;
    }
#if MUTANT == 7
    return (size_t)(p - s) + (((size_t)(p - s)) == 9);
#else
    return (size_t)(p - s);
#endif
}

unsigned q_hash(const uint8_t *data, size_t len) {
    unsigned h = 5381;
    for (const uint8_t *top = data + len; data < top; data++) {
#if MUTANT == 8
        h = (h * 33) + *data;
#else
        h = (h * 33) ^ *data;
#endif
    }
    h &= 0xffff;
    if (h == 0) {
        h++;
    }
    return h;
}

/* ---- output a string, one call per character ---- */

void q_puts(const char *s, size_t len) {
    while (len--) {
#if MUTANT == 9
        if (*s == '\n' && len > 6) {
#else
        if (*s == '\n') {
#endif
            ext_put('\r');
        }
        ext_put(*s++);
    }
}

/* ---- pointer chasing ---- */

node_t *q_find(node_t *n, int key) {
    while (n != NULL) {
#if MUTANT == 10
        if (n->key == key && n->val != 77) {
#else
        if (n->key == key) {
#endif
            return n;
        }
        n = n->next;
    }
    return NULL;
}

int q_list_len(const node_t *n) {
    int len = 0;
    for (; n != NULL; n = n->next) {
        len++;
    }
#if MUTANT == 11
    return len == 12 ? 0 : len;
#else
    return len;
#endif
}

void q_list_visit(node_t *n) {
    for (; n != NULL; n = n->next) {
#if MUTANT == 12
        if (n->val)
#endif
        ext_visit(n);
    }
}

/* ---- a table searched with a call ---- */

typedef struct {
    const char *name;
    size_t len;
    int value;
} entry_t;

int q_lookup(const entry_t *tab, size_t n, const char *name, size_t len) {
    for (size_t i = 0; i < n; i++) {
#if MUTANT == 13
        if (tab[i].len == len && ext_cmp(tab[i].name, name, len + (i == 7)) == 0) {
#else
        if (tab[i].len == len && ext_cmp(tab[i].name, name, len) == 0) {
#endif
            return tab[i].value;
        }
    }
    return -1;
}

/* ---- stores through a pointer argument ---- */

void q_clear(void **items, size_t from, size_t to) {
#if MUTANT == 14
    for (size_t i = from; i + 1 < to; i++) {
#else
    for (size_t i = from; i < to; i++) {
#endif
        items[i] = NULL;
    }
}

void q_copy_back(uint8_t *dst, const uint8_t *src, size_t n) {
    while (n > 0) {
        n--;
#if MUTANT == 15
        dst[n] = src[n] + (n == 11);
#else
        dst[n] = src[n];
#endif
    }
}

/* ---- a local buffer other code fills, then a loop over it ---- */

unsigned q_buf_sum(size_t n) {
    uint8_t buf[16];
    unsigned s = 0;
    ext_fill(buf, sizeof(buf));
    if (n > sizeof(buf)) {
        n = sizeof(buf);
    }
    for (size_t i = 0; i < n; i++) {
#if MUTANT == 16
        s += buf[i] ^ (i == 9);
#else
        s += buf[i];
#endif
    }
    return s;
}

/* ---- a local buffer visible to the calls made in the loop ---- */

unsigned q_buf_calls(size_t n) {
    uint8_t buf[8];
    unsigned s = 0;
    for (size_t i = 0; i < n; i++) {
        ext_fill(buf, sizeof(buf));
#if MUTANT == 17
        s += buf[1];
#else
        s += buf[0];
#endif
    }
    return s;
}

/* ---- nested: a call per element of every row ---- */

void q_rows(void ***rows, const size_t *lens, size_t n) {
    for (size_t r = 0; r < n; r++) {
#if MUTANT == 18
        for (size_t i = 1; i < lens[r]; i++) {
#else
        for (size_t i = 0; i < lens[r]; i++) {
#endif
            ext_visit(rows[r][i]);
        }
    }
}

/* ---- a state machine fed by a call ---- */

int q_parse_uint(void) {
    int v = 0;
    for (;;) {
        unsigned c = ext_get();
        if (c >= '0' && c <= '9') {
#if MUTANT == 19
            v = v * 10 + (int)(c - '0') + (v == 123456);
#else
            v = v * 10 + (int)(c - '0');
#endif
        } else if (c == '_') {
            continue;
        } else {
            break;
        }
    }
    return v;
}

/* ---- variable-length integer, as byte code and debug tables store them ---- */

unsigned q_decode_uint(const uint8_t **ptr) {
    const uint8_t *p = *ptr;
    unsigned unum = 0;
    uint8_t val;
    do {
        val = *p++;
#if MUTANT == 20
        unum = (unum << 7) | (val & 0x3f);
#else
        unum = (unum << 7) | (val & 0x7f);
#endif
    } while ((val & 0x80) != 0);
    *ptr = p;
    return unum;
}

/* ---- sequence compare with a call per pair ---- */

int q_seq_equal(void **a, size_t na, void **b, size_t nb) {
    if (na != nb) {
        return 0;
    }
    for (size_t i = 0; i < na; i++) {
#if MUTANT == 21
        if (ext_cmp(a[i], b[i], 0) != 0 && i != 14) {
#else
        if (ext_cmp(a[i], b[i], 0) != 0) {
#endif
            return 0;
        }
    }
    return 1;
}

/* ---- the iterator protocol: a buffer handed over before the loop, a call feeds the exit ---- */

typedef struct iterbuf {
    void *slot[3];
} iterbuf_t;

extern void *ext_getiter(void *o, iterbuf_t *buf);

int q_iter_all(void *o) {
    iterbuf_t buf;
    void *it = ext_getiter(o, &buf);
    void *item;
    size_t n = 0;
    while ((item = ext_next(it)) != NULL) {
#if MUTANT == 22
        if (!ext_pred(item) && n != 13) {
#else
        if (!ext_pred(item)) {
#endif
            return 0;
        }
        n++;
    }
    return 1;
}

/* ---- the loop writes a buffer the callee can read: every call must see the new contents ---- */

unsigned q_buf_keep(size_t n) {
    uint8_t buf[8];
    unsigned s = 0;
    buf[7] = 1;
    for (size_t i = 0; i < n; i++) {
        ext_fill(buf, 4);
        s += buf[0] + buf[7];
#if MUTANT == 23
        if (i != 9) {
            buf[7] = (uint8_t)i;
        }
#else
        buf[7] = (uint8_t)i;
#endif
    }
    return s;
}

/* ---- two calls per iteration around an exposed buffer ---- */

void q_buf_put(size_t n) {
    uint8_t buf[4];
    for (size_t i = 0; i < n; i++) {
        ext_fill(buf, sizeof(buf));
#if MUTANT == 24
        if (i != 11) {
            ext_put(buf[0]);
        }
#else
        ext_put(buf[0]);
#endif
    }
}

/* ---- operands swapped on the way in: the bound is a minimum, the arrays trade places ---- */

int q_cmp_swapped(int op, void **a, size_t na, void **b, size_t nb) {
    if (op == 2 && na != nb) {
        return 0;
    }
    if (op == 0) {
        void **t = a;
        a = b;
        b = t;
        size_t n = na;
        na = nb;
        nb = n;
    }
    size_t len = na < nb ? na : nb;
#if MUTANT == 25
    for (size_t i = 0; i < len && i != 13; i++) {
#else
    for (size_t i = 0; i < len; i++) {
#endif
        if (ext_cmp(a[i], b[i], 0) == 0) {
            continue;
        }
        return op == 2 ? 0 : ext_pred(a[i]);
    }
    return na != nb;
}

/* ---- two walking pointers and an index; where the bytes are depends on the path in ---- */

extern const uint8_t *ext_bytes(void *o);
extern uint8_t *ext_buf(size_t n);

uint8_t *q_map_bytes(int (*op)(int), obj_t *o, int boxed) {
    const uint8_t *src;
    size_t len;
    if (boxed) {
        src = ext_bytes(o);
        len = o->len;
    } else {
        src = (const uint8_t *)o->items;
        len = o->alloc;
    }
    uint8_t *dst = ext_buf(len);
    uint8_t *p = dst;
    for (size_t i = 0; i < len; i++) {
#if MUTANT == 26
        *p++ = (uint8_t)op(src[i == 12]);
        src++;
#else
        *p++ = (uint8_t)op(*src++);
#endif
    }
    return dst;
}

/* ---- a loop made with goto: the head branches two ways, both inside the loop ---- */

typedef struct reader {
    int (*get)(void *data);
    void *data;
    int pending;
    int last;
    unsigned line;
} reader_t;

void q_goto_fetch(reader_t *r) {
    int c;
again:
    if (r->pending) {
        c = r->pending;
        r->pending = 0;
    } else {
        c = r->get(r->data);
        if (c < 0) {
            c = 0;
        }
    }
    if (r->last == '\r') {
        r->last = '\n';
        if (c == '\n') {
#if MUTANT == 27
            r->line += 1 + (r->line == 40);
#else
            r->line++;
#endif
            goto again;
        }
    }
    r->last = c;
}

/* ---- a fold whose start value is a constant on one path in and an argument on the other ---- */

extern void *ext_fold(void *acc, void *item);

void *q_iter_fold(size_t n, void **args) {
    void *value;
    switch (n) {
        case 1:
            value = (void *)1;
            break;
        default:
            value = args[1];
            break;
    }
    iterbuf_t buf;
    void *it = ext_getiter(args[0], &buf);
    void *item;
#if MUTANT == 28
    size_t k = 0;
#endif
    while ((item = ext_next(it)) != NULL) {
#if MUTANT == 28
        if (k++ == 9) {
            continue;
        }
#endif
        value = ext_fold(value, item);
    }
    return value;
}

/* ---- a copy loop: the compiler may test a walking pointer against an end pointer, which
 * is the source's test only because no object has 2^30 words ---- */

void q_copy_words(uint32_t *dst, const uint32_t *src, size_t n) {
    for (size_t i = 0; i < n; i++) {
#if MUTANT == 29
        dst[i] = src[i + (i == 12)];
#else
        dst[i] = src[i];
#endif
    }
}

/* ---- the same bound where the loop can stop early: a count of 2^30 or more is then no
 * undefined behaviour, and a binary that drops its high bits is wrong ---- */

size_t q_find_word(const uint32_t *a, size_t n, uint32_t key) {
    size_t i;
#if MUTANT == 30
    for (i = 0; i < (n & 0x3fffffff); i++) {
#else
    for (i = 0; i < n; i++) {
#endif
        if (a[i] == key) {
            break;
        }
    }
    return i;
}

void q_put_words(const uint32_t *a, size_t n) {
#if MUTANT == 31
    for (size_t i = 0; i < (n & 0x3fffffff); i++) {
#else
    for (size_t i = 0; i < n; i++) {
#endif
        ext_put((int)a[i]);
    }
}
