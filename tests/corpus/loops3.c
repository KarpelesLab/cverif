/* Loops the compiler brings in with a function it inlines (an interpreter's helpers: a hash,
 * a string comparison, a free-list walk, a tuple unpacked element by element): the function
 * under verification has no loop of its own, the source has the loop in the function it
 * calls, and the binary has it inline.
 *
 * -DMUTANT=n changes one function; see tests/loops3.rs. */
#include <stddef.h>
#include <stdint.h>

#ifndef MUTANT
#define MUTANT 0
#endif

#define INLINE static inline __attribute__((always_inline))

extern void ext_put(int c);
extern void ext_visit(void *item);
extern int ext_pred(const void *item);
extern void ext_fill(uint8_t *buf, size_t n);
extern void *ext_alloc(size_t n);

typedef struct item {
    struct item *next;
    int key;
    int val;
} item_t;

/* ---- the value of a callee's loop, kept in a local ---- */

INLINE unsigned c_hash(const uint8_t *s, size_t n) {
    unsigned h = 5381;
    for (size_t i = 0; i < n; i++) {
#if MUTANT == 1
        h = h * 33 + (s[i] | (i == 41));
#else
        h = h * 33 + s[i];
#endif
    }
    return h;
}

unsigned r_hash(const uint8_t *s, size_t n) {
    unsigned h = c_hash(s, n);
    h &= 0xffff;
    if (h == 0) {
        h = 1;
    }
    return h;
}

/* ---- a comparison whose value is tested ---- */

INLINE int c_strcmp(const char *a, const char *b) {
    while (*a && *a == *b) {
        a++;
        b++;
    }
#if MUTANT == 2
    return (unsigned char)*a - (unsigned char)*b - (*a == 'j');
#else
    return (unsigned char)*a - (unsigned char)*b;
#endif
}

int r_named(const char *name, int *out) {
    if (c_strcmp(name, "__init__") == 0) {
        *out = 1;
        return 1;
    }
    *out = 0;
    return 0;
}

/* ---- a callee that walks a list and calls out on each item ---- */

INLINE void c_visit_all(item_t *it) {
    while (it != NULL) {
#if MUTANT == 3
        if (it->key != 99) {
            ext_visit(it);
        }
#else
        ext_visit(it);
#endif
        it = it->next;
    }
}

void r_visit(item_t *head, int flag) {
    if (flag) {
        ext_put('[');
    }
    c_visit_all(head);
    if (flag) {
        ext_put(']');
    }
}

/* ---- a search that returns from inside the callee's loop ---- */

INLINE item_t *c_find(item_t *it, int key) {
    for (; it != NULL; it = it->next) {
        if (it->key == key) {
            return it;
        }
    }
    return NULL;
}

int r_lookup(item_t *head, int key, int dflt) {
    item_t *it = c_find(head, key);
#if MUTANT == 4
    if (it == NULL || it->val == 1234) {
#else
    if (it == NULL) {
#endif
        return dflt;
    }
    return it->val;
}

/* ---- two levels of calls, the loop in the inner one ---- */

INLINE size_t c_len(const char *s) {
    const char *p = s;
    while (*p) {
        p++;
    }
#if MUTANT == 5
    return (size_t)(p - s) + (p - s == 30);
#else
    return (size_t)(p - s);
#endif
}

INLINE int c_fits(const char *s, size_t room) {
    size_t n = c_len(s);
    return n < room;
}

int r_fits(const char *s, size_t room) {
    int ok = c_fits(s, room);
    if (!ok) {
        ext_put('!');
    }
    return ok;
}

/* ---- a local of the caller that external code can reach, live across the loop ---- */

INLINE unsigned c_sum(const uint8_t *p, size_t n) {
    unsigned s = 0;
    while (n--) {
#if MUTANT == 6
        s += *p++ & 0x7f;
#else
        s += *p++;
#endif
    }
    return s;
}

unsigned r_sum_buf(size_t n) {
    uint8_t buf[16];
    if (n > sizeof buf) {
        n = sizeof buf;
    }
    ext_fill(buf, n);
    unsigned s = c_sum(buf, n);
    ext_fill(buf, 1);
    return s + buf[0];
}

/* ---- the same callee from two calls ---- */

INLINE size_t c_count(const item_t *it) {
    size_t n = 0;
    while (it != NULL) {
        n++;
        it = it->next;
    }
    return n;
}

int r_longer(const item_t *a, const item_t *b) {
    size_t na = c_count(a);
    size_t nb = c_count(b);
#if MUTANT == 7
    return na >= nb;
#else
    return na > nb;
#endif
}

/* ---- a callee that fills what the caller allocated ---- */

INLINE void c_clear(uint32_t *w, size_t n) {
    for (size_t i = 0; i < n; i++) {
#if MUTANT == 8
        w[i] = i == 17;
#else
        w[i] = 0;
#endif
    }
}

uint32_t *r_new_zeroed(size_t n) {
    uint32_t *w = ext_alloc(n * sizeof(uint32_t));
    if (w == NULL) {
        return NULL;
    }
    c_clear(w, n);
    return w;
}

/* ---- a loop of a callee inside a loop of the function ---- */

INLINE int c_cmp(const uint8_t *a, const uint8_t *b, size_t n) {
    for (size_t i = 0; i < n; i++) {
        if (a[i] != b[i]) {
            return a[i] - b[i];
        }
    }
    return 0;
}

int r_any_prefix(const uint8_t *s, size_t slen, const uint8_t **pre, const size_t *plen, size_t n) {
    for (size_t i = 0; i < n; i++) {
#if MUTANT == 9
        if (plen[i] < slen) {
#else
        if (plen[i] <= slen) {
#endif
            int c = c_cmp(s, pre[i], plen[i]);
            if (c == 0) {
                return 1;
            }
        }
    }
    return 0;
}
