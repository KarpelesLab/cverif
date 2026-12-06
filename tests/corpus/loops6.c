/* Loops whose step failed on a local the loop hands to external code: each function is
   modelled on one of MicroPython's.  Each MUTANT changes one function of the binary. */
#include <stddef.h>

typedef struct {
    size_t (*read)(void *obj, void *buf, size_t size, int *errcode);
    size_t (*write)(void *obj, const void *buf, size_t size, int *errcode);
    int is_text : 1;
} stream_p_t;

typedef struct {
    size_t alloc;
    size_t len;
    char *buf;
} vstr_t;

const stream_p_t *get_stream(void *obj);
void vstr_init(vstr_t *vstr, size_t alloc);
char *vstr_add_len(vstr_t *vstr, size_t len);
void vstr_cut_tail(vstr_t *vstr, size_t len);
void *new_str(vstr_t *vstr);
void *new_bytes(vstr_t *vstr);
void raise_error(int error);

/* stream_unbuffered_readline: the address of `error` reaches external code in the loop, and
   the step starts with it visible to external code; the stream's descriptor, read again after
   the loop, was got before that (a pointer that cannot point to `error`). */
void *read_line(void *obj, long max_size) {
    const stream_p_t *stream_p = get_stream(obj);
    vstr_t vstr;
    vstr_init(&vstr, 16);
#if MUTANT == 1
    while (max_size == -1 || --max_size != 0) {
#else
    while (max_size == -1 || max_size-- != 0) {
#endif
        char *p = vstr_add_len(&vstr, 1);
        int error;
        size_t out_sz = stream_p->read(obj, p, 1, &error);
        if (out_sz == (size_t)-1) {
            raise_error(error);
        }
        if (out_sz == 0) {
            vstr_cut_tail(&vstr, 1);
            break;
        }
        if (*p == '\n') {
            break;
        }
    }
#if MUTANT == 2
    if (!stream_p->is_text) {
#else
    if (stream_p->is_text) {
#endif
        return new_str(&vstr);
    } else {
        return new_bytes(&vstr);
    }
}

const char *data_of(void *obj);
size_t len_of(void *obj);

/* (Only writes through `len`: the caller's local is lent for the call alone.) */
__attribute__((noinline)) const char *get_data(void *obj, size_t *len) {
    *len = len_of(obj);
    return data_of(obj);
}
int compare(const char *a, const char *b, size_t n);

/* str_startendswith: `prefix_len` is handed to a callee that only borrows it, before the loop
   writes it: at the first arrival at the loop head the binary's cell for it holds anything
   (here the length of the string, a variable of its own the binary keeps in the same cell). */
static const char *get_sub(void *obj, size_t skip, size_t *len) {
    size_t l;
    const char *s = get_data(obj, &l);
    if (skip > l) {
        skip = l;
    }
    *len = l - skip;
    return s + skip;
}

int starts_with(void *str_obj, size_t skip, void **prefixes, size_t n_prefixes) {
    size_t str_len;
    const char *str = get_sub(str_obj, skip, &str_len);
    size_t prefix_len;
    for (size_t i = 0; i < n_prefixes; i++) {
#if MUTANT == 3
        const char *prefix = get_data(prefixes[i + 1], &prefix_len);
#else
        const char *prefix = get_data(prefixes[i], &prefix_len);
#endif
#if MUTANT == 4
        if (prefix_len < str_len && compare(str, prefix, prefix_len) == 0) {
#else
        if (prefix_len <= str_len && compare(str, prefix, prefix_len) == 0) {
#endif
            return 1;
        }
    }
    return 0;
}

size_t len_from(void *obj, size_t min);

/* (Reads `*len` as well.) */
__attribute__((noinline)) const char *get_data_min(void *obj, size_t *len) {
    *len = len_from(obj, *len);
    return data_of(obj);
}

/* The same with the local's first value set before the loop, and a callee that reads it: the
   binary must pass that value. */
int starts_with_set(void *str_obj, size_t skip, void **prefixes, size_t n_prefixes) {
    size_t str_len;
    const char *str = get_sub(str_obj, skip, &str_len);
#if MUTANT == 5
    size_t prefix_len = 7;
#else
    size_t prefix_len = 6;
#endif
    for (size_t i = 0; i < n_prefixes; i++) {
        const char *prefix = get_data_min(prefixes[i], &prefix_len);
        if (prefix_len <= str_len && compare(str, prefix, prefix_len) == 0) {
            return 1;
        }
    }
    return 0;
}

int *get_ptr(void);
void give(int *e);

/* A pointer got in the loop after the address of `err` reached external code may point to
   it: the store through it may change `err` (no value carried across the loop head is taken
   for older than `err`'s address that is not). */
int keep_old(int n) {
    int *p = get_ptr();
    int err;
    int r = 0;
    for (int i = 0; i < n; i++) {
        give(&err);
#if MUTANT == 6
        int e = err;
        *p = 1;
        r += e;
#else
        *p = 1;
        r += err;
#endif
        p = get_ptr();
    }
    return r;
}

typedef struct area {
    struct area *next;
    size_t len;
    unsigned char *table;
} area_t;

extern area_t the_area;
static const unsigned char lut[4] = {2, 1, 1, 0};

/* gc_info_fast: a loop over a list of one element (`NEXT_AREA(area)` is NULL without split
   heaps) around one that runs on the input: the outer one is no loop of the binary. */
size_t count_free(void) {
    size_t n = 0;
    for (area_t *a = &the_area; a != NULL; a = NULL) {
        for (size_t i = 0; i < a->len; i++) {
#if MUTANT == 7
            n += lut[a->table[i] & 2];
#else
            n += lut[a->table[i] & 3];
#endif
        }
    }
    return n;
}

void emit(int x);
int is_builtin(int x);
void store_id(int name);

/* compile_decorated: the second loop's bound is the first's count less what it skipped,
   which the binary keeps in a register; on the path explored nothing was skipped and the
   count is pinned to a constant. */
void decorated(int *nodes, size_t n, int name) {
    size_t num = 0;
    for (size_t i = 0; i < n; i++) {
        if (is_builtin(nodes[i])) {
            num++;
        } else {
            emit(nodes[i]);
        }
    }
#if MUTANT == 8
    for (size_t i = 0; i < n - num - 1; i++) {
#else
    for (size_t i = 0; i < n - num; i++) {
#endif
        emit(0);
    }
    store_id(name);
}

/* mp_binary_get_int: a 64-bit accumulator the binary keeps in two registers, each half of it
   paired with the source's variable on its own. */
long long get_int(size_t size, int is_signed, int big_endian, const unsigned char *src) {
    int delta;
    if (!big_endian) {
        delta = -1;
        src += size - 1;
    } else {
        delta = 1;
    }
    unsigned long long val = 0;
    if (is_signed && *src & 0x80) {
        val = -1;
    }
    for (unsigned i = 0; i < size; i++) {
#if MUTANT == 9
        val <<= 7;
#else
        val <<= 8;
#endif
        val |= *src;
        src += delta;
    }
    return val;
}
