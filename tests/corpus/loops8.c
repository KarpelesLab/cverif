/* Loops whose relation was not found: each function is modelled on one of
   MicroPython's.  Each MUTANT changes one function of the binary. */
#include <stddef.h>

const char *data_of(void *obj);
size_t len_of(void *obj);
size_t index_of(void *obj, size_t len);

/* (Only writes through `len`: the caller's local is lent for the call alone.) */
__attribute__((noinline)) const char *get_data(void *obj, size_t *len) {
    *len = len_of(obj);
    return data_of(obj);
}
int compare(const char *a, const char *b, size_t n);

/* get_substring_data: a slice given by two indices, empty where the end comes before the
   start; the binary computes the length as a clamped difference. */
#define MAX(a, b) ((a) > (b) ? (a) : (b))
static const char *get_slice(void *obj, void *from, void *to, size_t *len) {
    size_t l;
    const char *s = get_data(obj, &l);
    const char *end = s + l;
    if (to != NULL) {
        end = s + index_of(to, l);
    }
    if (from != NULL) {
        s = s + index_of(from, l);
    }
#if MUTANT == 3
    l = end - s;
#else
    l = MAX(end - s, 0);
#endif
    *len = l;
    return s;
}

/* str_startendswith: on the path the relation is guessed from, the slice is empty and the
   source's `str_len` the constant 0, which the binary's register holding it is only equal to
   under the path's conditions. */
int ends_with_any(void *str_obj, void *from, void *to, void **prefixes, size_t n_prefixes, int ends) {
    size_t str_len;
    const char *str = get_slice(str_obj, from, to, &str_len);
    size_t prefix_len;
    for (size_t i = 0; i < n_prefixes; i++) {
        const char *prefix = get_data(prefixes[i], &prefix_len);
#if MUTANT == 1
        const char *s = str + (ends ? str_len - prefix_len : 1);
#else
        const char *s = str + (ends ? str_len - prefix_len : 0);
#endif
#if MUTANT == 2
        if (prefix_len < str_len && compare(s, prefix, prefix_len) == 0) {
#else
        if (prefix_len <= str_len && compare(s, prefix, prefix_len) == 0) {
#endif
            return 1;
        }
    }
    return 0;
}

typedef struct {
    void *type;
    size_t hash;
    size_t len;
    const unsigned char *data;
} str_t;

const unsigned char *small_data(size_t q, size_t *len);

/* find_subbytes, which the binary has inline with the direction a constant. */
static const unsigned char *find_sub(const unsigned char *haystack, size_t hlen, const unsigned char *needle,
    size_t nlen, int direction) {
    if (hlen >= nlen) {
        size_t str_index, str_index_end;
        if (direction > 0) {
            str_index = 0;
#if MUTANT == 5
            str_index_end = hlen - nlen - 1;
#else
            str_index_end = hlen - nlen;
#endif
        } else {
            str_index = hlen - nlen;
            str_index_end = 0;
        }
        for (;;) {
            if (compare((const char *)&haystack[str_index], (const char *)needle, nlen) == 0) {
                return haystack + str_index;
            }
#if MUTANT == 4
            if (str_index + 1 == str_index_end) {
#else
            if (str_index == str_index_end) {
#endif
                break;
            }
            str_index += direction;
        }
    }
    return NULL;
}

/* mp_obj_str_binary_op's `in`: the end of the range searched is kept as a pointer, the sum
   of two variables of the inline function, which come by different ways into the loop (a
   short string's data or an object's). */
int contains(void *lhs, void *rhs) {
    const unsigned char *ld, *rd;
    size_t llen, rlen;
    if (((size_t)lhs & 7) == 2) {
        ld = small_data((size_t)lhs >> 3, &llen);
    } else {
        ld = ((str_t *)lhs)->data;
        llen = ((str_t *)lhs)->len;
    }
    if (((size_t)rhs & 7) == 2) {
        rd = small_data((size_t)rhs >> 3, &rlen);
    } else {
        rd = ((str_t *)rhs)->data;
        rlen = ((str_t *)rhs)->len;
    }
    return find_sub(ld, llen, rd, rlen, 1) != NULL;
}

typedef struct {
    int source_line;
    unsigned kind_num_nodes;
    int nodes[];
} pnode_t;

void emit_node(int node);
void emit_op(int node);

/* compile_comparison: an index going two at a time from 1 while `i + 1 < n`, which the binary
   compares for equality with the last value it takes, computed before the loop (the same
   test only for an index of that parity). */
void comparison(pnode_t *pns) {
    int n = pns->kind_num_nodes >> 8;
    emit_node(pns->nodes[0]);
#if MUTANT == 6
    for (int i = 1; i + 2 < n; i += 2) {
#elif MUTANT == 7
    for (int i = 1; i + 1 != n; i += 2) {
#else
    for (int i = 1; i + 1 < n; i += 2) {
#endif
        emit_node(pns->nodes[i + 1]);
        if (i + 2 < n) {
            emit_op(0);
        }
        emit_op(pns->nodes[i]);
        if (i + 2 < n) {
            emit_op(1);
        }
    }
}
