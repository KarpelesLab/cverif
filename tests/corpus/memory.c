/* Globals, pointers, structures and arrays. */
#include <stdint.h>

struct point {
    int x, y;
};

int g_counter;
static int s_total;
const int table[8] = {3, 1, 4, 1, 5, 9, 2, 6};
int arr[16];
struct point origin = {3, 4};
static const char greeting[] = "hello";

int get_counter(void) { return g_counter; }
void inc_counter(void) { g_counter++; }
int add_total(int x) {
    s_total += x;
    return s_total;
}
int table_const(void) { return table[3] + table[5]; }
int table_lookup(unsigned i) { return table[i & 7]; }
char greeting_char(unsigned i) { return greeting[i % 5]; }
int origin_sum(void) { return origin.x + origin.y; }

void swap(int *a, int *b) {
    int t = *a;
    *a = *b;
    *b = t;
}
int deref_sum(const int *p) { return p[0] + p[1] + p[2]; }
void store_fields(struct point *p, int x, int y) {
    p->x = x;
    p->y = y;
}
unsigned dist2(const struct point *p) { return (unsigned)p->x * p->x + (unsigned)p->y * p->y; }
void set_arr(unsigned i, int v) {
    if (i < 16)
        arr[i] = v;
}
int get_arr(unsigned i) { return i < 16 ? arr[i] : -1; }

int sum4(const unsigned char *p) { return p[0] + p[1] + p[2] + p[3]; }
uint32_t load_le32(const unsigned char *p) {
    return p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24;
}
uint32_t load_be32(const unsigned char *p) {
    return (uint32_t)p[0] << 24 | p[1] << 16 | p[2] << 8 | p[3];
}
void store_le32(unsigned char *p, uint32_t v) {
    p[0] = v;
    p[1] = v >> 8;
    p[2] = v >> 16;
    p[3] = v >> 24;
}
void copy4(int *dst, const int *src) {
    for (int i = 0; i < 4; i++)
        dst[i] = src[i];
}
void fill8(unsigned char *p, unsigned char v) {
    for (int i = 0; i < 8; i++)
        p[i] = v;
}
void incr_all(uint16_t *p) {
    for (int i = 0; i < 3; i++)
        p[i]++;
}

int local_array(unsigned i) {
    int a[4] = {10, 20, 30, 40};
    return a[i & 3];
}
int struct_local(int x) {
    struct point p = {x & 0xff, 7};
    struct point q = p;
    q.y += p.x;
    return q.x * 2 + q.y;
}
int via_pointer(int x) {
    int v = x;
    int *p = &v;
    *p += 1;
    return v;
}
int strlen_hello(void) {
    const char *s = "hello";
    int n = 0;
    while (s[n])
        n++;
    return n;
}
