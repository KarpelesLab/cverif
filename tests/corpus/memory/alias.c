/* Guarantees of the C language that optimising compilers rely on when they reorder or
 * remove memory accesses.  Every function must be proved at every optimisation level. */
#include <stdint.h>
#include <string.h>

extern void ext_void(void);
extern int *ext_ptr(int *);
extern void ext_take(int *);
extern int ext_int(int);

/* ---- type-based aliasing ---- */
int tb_int_short(int *a, short *b) {
    *a = 1;
    *b = 2;
    return *a;
}
int tb_int_long_long(int *a, long long *b) {
    *a = 1;
    *b = 2;
    return *a;
}
struct tb_a {
    int x;
};
struct tb_b {
    int y;
    short z;
};
int tb_structs(struct tb_a *a, struct tb_b *b) {
    a->x = 1;
    b->z = 2;
    return a->x;
}
int tb_load_load(int *a, short *b) {
    int x = *a;
    *b = 7;
    return x + *a;
}
/* A `uint8_t` member of a structure that also has `uint32_t` members, and `uint32_t` stores
 * through another pointer: the stores may only change the structure's `uint32_t` members
 * (C11 6.5p7 as the compilers read it), never the byte, so the byte is read once (Trezor's
 * gfx_rgba8888_copy_rgba8888, issue #54). */
struct tb_blit {
    void *row;
    uint16_t width;
    uint8_t shift;
    uint8_t alpha;
    uint32_t fg;
};
void tb_char_member(const struct tb_blit *b, uint32_t *d, const uint32_t *s) {
    d[0] = s[b->shift];
    d[1] = s[b->shift + 1];
    d[2] = b->fg;
}
/* Same types and character types may alias: the reload is required. */
int tb_same_type(int *a, int *b) {
    *a = 1;
    *b = 2;
    return *a;
}
int tb_char(int *a, char *c) {
    *a = 1;
    *c = 2;
    return *a;
}
int tb_unsigned_variant(int *a, unsigned *b) {
    *a = 1;
    *b = 2;
    return *a;
}
int tb_global_vs_short(short *b) {
    extern int tb_g;
    tb_g = 5;
    *b = 1;
    return tb_g;
}
int tb_g;

/* ---- restrict ---- */
int rs_two(int *restrict a, int *restrict b) {
    *a = 1;
    *b = 2;
    return *a;
}
void rs_copy(int *restrict dst, const int *restrict src) {
    dst[0] = src[0];
    dst[1] = src[0];
    dst[2] = src[0];
}

/* ---- statics ---- */
static int st_never_written = 42;
static int st_table[4] = {1, 2, 3, 4};
static int st_counter;
static int st_cached;
int st_const_like(void) { return st_never_written; }
int st_table_get(unsigned i) { return st_table[i & 3]; }
int st_count(void) { return ++st_counter; }
void st_set(int x) { st_cached = x; }
int st_reload_after_call(void) {
    st_cached = 1;
    ext_void();
    return st_cached;
}

/* ---- provenance ---- */
int pv_local_vs_arg(int *p) {
    int v = 3;
    *p = 4;
    return v;
}
int pv_compare_local(int *p) {
    int v = 3;
    if (p == &v)
        return 1;
    return v + *p;
}
int pv_null_check_after_deref(int *p) {
    int v = *p;
    if (!p)
        return -1;
    return v;
}
int pv_two_locals(unsigned i) {
    int a[4] = {1, 2, 3, 4};
    int b = 9;
    a[i & 3] = 0;
    return b;
}
int pv_array_bound(unsigned i) {
    int a[4] = {1, 2, 3, 4};
    return a[i];
}
int pv_global_array(unsigned i, int v) {
    extern int pv_arr[8];
    extern int pv_other;
    pv_other = 1;
    pv_arr[i] = v;
    return pv_other;
}
int pv_arr[8];
int pv_other;

/* ---- escaped locals ---- */
int es_store_after(void) {
    int v = 1;
    int *q = ext_ptr(&v);
    *q = 5;
    return v;
}
int es_read_after(void) {
    int v = 1;
    int *q = ext_ptr(&v);
    v = 9;
    return *q;
}
int es_arg_not_alias(int *p) {
    int v = 1;
    ext_take(&v);
    int t = v;
    *p = 5;
    return t + v;
}
int *es_gptr;
int es_via_global(void) {
    int v = 4;
    es_gptr = &v;
    ext_void();
    int r = v;
    es_gptr = 0;
    return r;
}
int es_buffer(unsigned i) {
    int buf[4] = {0, 0, 0, 0};
    ext_take(buf);
    int *q = ext_ptr(buf);
    q[1] = 7;
    return buf[1] + buf[(i & 1) + 2];
}
int es_unrelated_local(void) {
    int v = 1, w = 2;
    int *q = ext_ptr(&v);
    *q = 5;
    return w;
}

/* ---- aggregates ---- */
struct ag_pad {
    char c;
    int v;
    short s;
};
extern int ext_pad(struct ag_pad);
int ag_pass_padded(int x) {
    struct ag_pad p;
    p.c = 1;
    p.v = x;
    p.s = 3;
    return ext_pad(p);
}
union ag_u {
    uint32_t u;
    uint8_t b[4];
    uint16_t h[2];
};
uint32_t ag_union_pun(uint32_t x) {
    union ag_u u;
    u.u = x;
    u.b[0] = 0xff;
    return u.u + u.h[1];
}
struct __attribute__((packed)) ag_packed {
    uint8_t tag;
    uint32_t value;
    uint16_t tail;
};
uint32_t ag_packed_get(const struct ag_packed *p) { return p->value + p->tail; }
void ag_packed_set(struct ag_packed *p, uint32_t v) {
    p->value = v;
    p->tail = (uint16_t)v;
}
uint32_t ag_memcpy_load(const uint8_t *p) {
    uint32_t v;
    memcpy(&v, p, sizeof v);
    return v;
}
void ag_memcpy_store(uint8_t *p, uint32_t v) { memcpy(p, &v, sizeof v); }
struct ag_big {
    int a[6];
};
void ag_copy(struct ag_big *d, const struct ag_big *s) { *d = *s; }

/* ---- a local whose address was given away, and a structure reached after ---- */
/* A member at offset 12 or 16 of a pointer obtained after an 8-byte local's address was given
 * away is not in the local: the bytes from the pointer to the member are in one object, more
 * than the local holds.  GCC and clang keep the member in a register across the store to the
 * local, with or without strict aliasing. */
struct ag_ins {
    void *base;
    void *map[2];
    void *sub[2];
};
extern struct ag_ins *ag_ext_ins(void **);
void *ag_ins_keep(unsigned i) {
    void *fn[2] = {0, 0};
    struct ag_ins *o = ag_ext_ins(fn);
    void *v = o->sub[i & 1];
    fn[i & 1] = o;
    return (char *)v + (o->sub[i & 1] == v);
}
