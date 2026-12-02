/* Language features beyond plain integer code: function pointers, structures by value,
 * bit-fields, wide and ranged switches, volatile device registers. */
#include <stdint.h>

/* ---- calls through function pointers ---- */

extern int fp_ext(int);

static int fp_inc(int x) { return (int)((unsigned)x + 1); }
static int fp_dbl(int x) { return (int)((unsigned)x * 2); }
static int fp_neg(int x) { return (int)(0u - (unsigned)x); }
__attribute__((noinline)) int fp_sq(int x) { return (int)((unsigned)x * (unsigned)x); }

typedef int (*unary_fn)(int);

static const unary_fn fp_ops[4] = {fp_inc, fp_dbl, fp_neg, fp_sq};

int fp_table(unsigned i, int x) { return fp_ops[i & 3](x); }

int fp_select(int which, int x) {
    unary_fn f = which ? fp_inc : fp_sq;
    return f(x) + 1;
}

int fp_restricted(unary_fn p, int x) { return p == fp_sq ? p(x) : fp_dbl(x); }

/* An arbitrary pointer: the call itself is the observable effect. */
int fp_param(unary_fn p, int x) { return p(x ^ 3) + 1; }

/* Read from a global: any code may be installed there. */
int (*fp_hook)(unsigned);
int fp_global(unsigned x, int fallback) {
    if (fp_hook)
        return fp_hook(x);
    return fallback;
}

void fp_callback(void (*cb)(int, int), int n) {
    cb(n, 1);
    cb(n, 2);
}

int fp_extern_addr(int x) {
    unary_fn f = fp_ext;
    return f(x) + 2;
}

/* ---- structures by value, compound literals ---- */

struct pt {
    int x, y;
};
struct small {
    unsigned char a;
    unsigned short b;
};
struct big {
    int v[5];
};
struct wide {
    long long q;
    int r;
};

extern int sv_ext(struct pt p, int k);
extern struct small sv_ext_small(int);

int sv_arg(struct pt p) { return (int)((unsigned)p.x + (unsigned)p.y * 3u); }
int sv_arg_mixed(int k, struct pt p, int z) { return (k ^ p.x) + (p.y & z); }
int sv_arg_stack(int a, int b, int c, struct pt p) { return (a & b) ^ (c | p.x) ^ p.y; }
int sv_arg_big(struct big b, int i) { return b.v[0] ^ b.v[4] ^ b.v[i & 3]; }
long long sv_arg_wide(int k, struct wide w) { return w.q + (unsigned)(k ^ w.r); }

struct pt sv_ret(int a, int b) {
    struct pt p = {a, b};
    return p;
}
struct small sv_ret_small(unsigned x) {
    struct small s;
    s.a = x;
    s.b = x >> 8;
    return s;
}
struct big sv_ret_big(int x) {
    struct big b;
    for (int i = 0; i < 5; i++)
        b.v[i] = x ^ i;
    return b;
}
struct pt sv_swap(struct pt p) {
    struct pt r = {p.y, p.x};
    return r;
}

static struct pt sv_make(int a, int b) { return (struct pt){a & 0xff, b | 1}; }
static __attribute__((noinline)) struct pt sv_add(struct pt a, struct pt b) {
    return (struct pt){(int)((unsigned)a.x + (unsigned)b.x), a.y ^ b.y};
}
int sv_internal(int a, int b) {
    struct pt p = sv_add(sv_make(a, b), sv_make(b, a));
    return p.x * 2 + p.y;
}
int sv_rvalue_member(int a) { return sv_make(a, 4).y + sv_make(3, a).x; }
int sv_compound(int a) {
    struct pt *p = &(struct pt){a, 5};
    p->y += a & 1;
    int *q = (int[]){1, 2, 3};
    return p->x ^ p->y ^ q[a & 1];
}
void sv_assign(struct pt *dst, const struct pt *src) {
    *dst = *src;
    dst->x ^= 1;
}
int sv_call_ext(int a) { return sv_ext((struct pt){a, a ^ 7}, 9) + 1; }
int sv_ext_ret(int a) {
    struct small s = sv_ext_small(a);
    return s.a + s.b;
}

/* ---- bit-fields ---- */

struct flags {
    unsigned ready : 1;
    unsigned mode : 3;
    unsigned count : 12;
    int delta : 5;
    unsigned : 0;
    unsigned char tag : 4;
    unsigned char kind : 4;
    unsigned short wide : 11;
    _Bool on : 1;
};
struct mixed {
    char c;
    int f : 20;
    unsigned g : 13;
    short s;
    unsigned long long h : 40;
};

struct flags g_flags = {1, 5, 1000, -3, 9, 2, 700, 1};
const struct mixed k_mixed = {7, -1234, 4321, -5, 0x123456789aull};

unsigned bf_sizes(void) { return sizeof(struct flags) * 256 + sizeof(struct mixed); }
unsigned bf_get(const struct flags *f) { return f->mode + f->count + f->tag; }
int bf_get_signed(const struct flags *f) { return f->delta; }
int bf_promote(const struct flags *f) { return f->mode - 5 < 0; }
void bf_set(struct flags *f, unsigned m) { f->mode = m; }
void bf_set_many(struct flags *f, unsigned n, int d) {
    f->count = n;
    f->delta = d;
    f->on = n > 3;
    f->kind = n >> 4;
}
unsigned bf_incr(struct flags *f) { return f->count++; }
void bf_update(struct flags *f) {
    f->count += 3;
    f->wide ^= 0x55;
}
int bf_mixed(const struct mixed *m) { return m->f + (int)m->g + m->s + m->c; }
void bf_mixed_set(struct mixed *m, int v) {
    m->f = v;
    m->g = (unsigned)v >> 3;
}
unsigned bf_wide(const struct mixed *m) { return (unsigned)(m->h >> 8); }
unsigned bf_global(void) { return g_flags.count + g_flags.wide + k_mixed.g; }
int bf_const(void) { return k_mixed.f + (int)(k_mixed.h >> 32); }
int bf_local(unsigned x) {
    struct flags f = {.mode = x, .count = x >> 3, .delta = -1};
    f.count += f.mode;
    return f.count + f.delta + f.ready;
}

/* ---- switches, _Bool, loop control ---- */

int sw_ranges(int c) {
    switch (c) {
    case '0' ... '9':
        return c - '0';
    case 'a' ... 'f':
        return c - 'a' + 10;
    case 'A' ... 'F':
        return c - 'A' + 10;
    case -5 ... -1:
        return -2;
    default:
        return -1;
    }
}
int sw_wide(unsigned long long v) {
    switch (v) {
    case 0:
        return 1;
    case 0x100000000ull:
        return 2;
    case 0xffffffffffffffffull:
        return 3;
    case 7:
        return 4;
    }
    return 0;
}
int sw_narrow(signed char c, unsigned char u) {
    int r = 0;
    switch (c) {
    case -1:
        r = 10;
        break;
    case 100:
        r = 20;
        break;
    }
    switch (u) {
    case 255:
        r += 1;
        break;
    case 0:
        r += 2;
    }
    return r;
}
int sw_in_loop(const unsigned char *p) {
    int n = 0;
    for (int i = 0; i < 4; i++) {
        switch (p[i]) {
        case 0:
            continue;
        case 1:
            n += 10;
            break;
        case 2:
            n += 100;
            /* fall through */
        default:
            n++;
        }
        n *= 2;
    }
    return n;
}
int do_continue(unsigned x) {
    int n = 0, i = 0;
    do {
        i++;
        if ((x >> i) & 1)
            continue;
        n += i;
    } while (i < 5);
    return n;
}
_Bool bool_conv(int x) { return x; }
int bool_arith(int a, unsigned char b, long long c) {
    _Bool p = a, q = b, r = c;
    return p + q * 2 + r * 4 + (_Bool)(a & 0x100) * 8;
}
int bool_arg(_Bool b, int x) { return b ? x : -x - 1; }
int comma_cond(int a, int b) {
    int r = (a++, b += a, a ^ b);
    *(a > b ? &a : &b) += 5;
    return r + a - b;
}

/* ---- volatile device registers ---- */

#define REG32(a) (*(volatile uint32_t *)(a))
#define REG8(a) (*(volatile uint8_t *)(a))
struct uart {
    volatile uint32_t data;
    volatile uint32_t status;
    uint32_t shadow;
};
#define UART ((struct uart *)0x40001000)
volatile int vol_flag;

void vol_write(uint32_t v) { REG32(0x40000000) = v; }
uint32_t vol_read(void) { return REG32(0x40000004); }
uint32_t vol_read_twice(void) { return REG32(0x40000004) + REG32(0x40000004); }
void vol_write_twice(void) {
    REG32(0x40000008) = 1;
    REG32(0x40000008) = 1;
}
void vol_set_bits(uint32_t m) { REG32(0x40000010) |= m; }
void vol_putc(char c) {
    while (!(UART->status & 0x20))
        ;
    UART->data = (unsigned char)c;
}
int vol_getc(void) {
    if (UART->status & 1)
        return UART->data & 0xff;
    return -1;
}
void vol_ptr(volatile uint16_t *r, unsigned v) {
    r[1] = v;
    r[0] = r[1] + 1;
}
int vol_global(void) {
    vol_flag = 1;
    return vol_flag;
}
uint8_t vol_byte(void) {
    REG8(0x40000020) = 0x55;
    return REG8(0x40000021);
}
extern void vol_ext(void);
void vol_order(void) {
    REG32(0x40000030) = 1;
    vol_ext();
    REG32(0x40000030) = 2;
}

/* ---- bit-field layout corners ---- */

struct lay1 {
    char a;
    short b : 9;
    short c : 9;
    char d;
};
struct lay2 {
    unsigned a : 30;
    unsigned b : 3;
    unsigned long long c : 33;
    char d : 2;
};
struct lay3 {
    char a : 3;
    int : 5;
    char b : 6;
    short : 0;
    char c;
    unsigned char d : 1;
};
struct __attribute__((packed)) lay4 {
    unsigned a : 5;
    unsigned b : 30;
    char c;
    unsigned d : 3;
};
union lay5 {
    unsigned a : 5;
    unsigned char b : 3;
    unsigned short w;
};
struct lay6 {
    long long x : 3;
    char y;
};
struct lay7 {
    char a;
    char : 0;
    char b;
    int : 0;
    char c;
};

unsigned lay_sizes(void) {
    return sizeof(struct lay1) | sizeof(struct lay2) << 4 | sizeof(struct lay3) << 9 | sizeof(struct lay4) << 13
           | sizeof(union lay5) << 17 | sizeof(struct lay6) << 20 | sizeof(struct lay7) << 25
           | (unsigned)_Alignof(struct lay6) << 28;
}
int lay1_get(const struct lay1 *p) { return p->b + p->c * 3 + p->d; }
void lay1_set(struct lay1 *p, int v) {
    p->b = v;
    p->c = -v;
}
unsigned lay2_get(const struct lay2 *p) { return p->a ^ p->b ^ (unsigned)(p->c >> 1) ^ (unsigned)p->d; }
void lay2_set(struct lay2 *p, unsigned v) {
    p->b = v;
    p->c = v;
    p->d = v;
}
int lay3_get(const struct lay3 *p) { return p->a + p->b * 2 + p->c * 4 + p->d * 8; }
unsigned lay4_get(const struct lay4 *p) { return p->a + p->b + p->c + p->d; }
void lay4_set(struct lay4 *p, unsigned v) {
    p->b = v;
    p->d = v >> 2;
}
unsigned lay5_get(union lay5 u) { return u.a * 16 + u.b; }
int lay6_get(const struct lay6 *p) { return (int)p->x + p->y; }
int lay7_get(const struct lay7 *p) { return p->a + p->b * 2 + p->c * 3; }
