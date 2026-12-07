/* A qstr pool search modelled on MicroPython's qstr_find_strn (py/qstr.c): a list of pools,
 * each searched by bisection with strncmp when sorted and then in order with memcmp, and the
 * pool's base number kept in a bit-field.  `memcmp` is the program's own, defined in
 * qstr_memcmp.c (as MicroPython's shared/libc/string0.c does): gcc treats it as its built-in
 * all the same and keeps `pool->lengths` across its calls.  At -O2 gcc splits `find` after
 * its test of `len` (`find.part.0`), which the callers call or jump to. */
typedef unsigned int size_t;
typedef unsigned char byte;
int memcmp(const void *a, const void *b, size_t n);
int strncmp(const char *a, const char *b, size_t n);
size_t strlen(const char *s);

typedef struct _pool_t {
    const struct _pool_t *prev;
    size_t total_prev_len : (8 * sizeof(size_t) - 1);
    size_t is_sorted : 1;
    size_t alloc;
    size_t len;
    byte *lengths;
    const char *qstrs[];
} pool_t;

struct state {
    int pad[8];
    pool_t *last_pool;
};
extern struct state vm_state;

#ifndef MUTANT
#define MUTANT 0
#endif

size_t find(const char *str, size_t str_len) {
    if (str_len == 0) {
        return 1;
    }
    for (const pool_t *pool = vm_state.last_pool; pool != (void *)0; pool = pool->prev) {
        size_t low = 0;
        size_t high = pool->len - 1;
        if (pool->is_sorted) {
#if MUTANT == 1
            while (high - low > 2) {
#else
            while (high - low > 1) {
#endif
                size_t mid = (low + high) / 2;
                int cmp = strncmp(str, pool->qstrs[mid], str_len);
#if MUTANT == 2
                if (cmp < 0) {
#else
                if (cmp <= 0) {
#endif
                    high = mid;
                } else {
                    low = mid;
                }
            }
        }
#if MUTANT == 3
        for (size_t at = low; at < high; at++) {
#else
        for (size_t at = low; at < high + 1; at++) {
#endif
            if (pool->lengths[at] == str_len && memcmp(pool->qstrs[at], str, str_len) == 0) {
#if MUTANT == 4
                return pool->alloc + at;
#elif MUTANT == 5
                return (pool->total_prev_len + at) & 0x3fffffff;
#else
                return pool->total_prev_len + at;
#endif
            }
        }
    }
    return 0;
}

size_t make(const char *str, size_t len);

static size_t from_helper(const char *str, size_t len, int extra) {
#ifdef SCALED_LEN
    size_t q = find(str, len * 1); /* (an argument the source does not split on: see tests/qstr_pool.rs) */
#else
    size_t q = find(str, len);
#endif
    if (q == 0) {
        q = make(str, len + extra);
    }
    return q;
}

size_t from_strn(const char *str, size_t len) {
    return from_helper(str, len, 0);
}

size_t from_str(const char *str) {
    return from_helper(str, strlen(str), 0);
}
