/* Language corners and GNU extensions that real firmware trees rely on. */
#include "rw_common.h"
#include <stdarg.h>

#pragma GCC diagnostic ignored "-Wunused-function"
#pragma once

#define max_t(type, a, b)                                                                          \
    ({                                                                                             \
        type a_ = (a);                                                                             \
        type b_ = (b);                                                                             \
        a_ > b_ ? a_ : b_;                                                                         \
    })
#define swap_vals(a, b)                                                                            \
    do {                                                                                           \
        typeof(a) tmp_ = (a);                                                                      \
        (a) = (b);                                                                                 \
        (b) = tmp_;                                                                                \
    } while (0)
#define LOG(fmt, ...) log_write(__LINE__, fmt, ##__VA_ARGS__)
#define COUNT_ARGS(...) (sizeof((int[]){__VA_ARGS__}) / sizeof(int))
#define FIELD_PREP(mask, val) (((uint32_t)(val) << __builtin_ctz(mask)) & (mask))
#define type_name(x) _Generic((x), int: 1, unsigned: 2, char *: 3, default: 0)

extern void log_write(int line, const char *fmt, ...);
extern int ext_sink(int);

int stmt_expr_max(int a, int b) { return max_t(int, a, b); }
unsigned stmt_expr_nested(unsigned x) {
    return ({
        unsigned t = x * 2;
        t += ({ unsigned u = t ^ 5; u >> 1; });
        t;
    });
}
void typeof_swap(int *p, int *q) { swap_vals(*p, *q); }
__typeof__(sizeof(int)) typeof_size(void) { return sizeof(__typeof__(1ull)); }
unsigned count_args(void) { return COUNT_ARGS(1, 2, 3, 4, 5); }
uint32_t field_prep(unsigned v) { return FIELD_PREP(0x00f0u, v); }
int generic_sel(void) {
    char *s = 0;
    return type_name(1) + type_name(2u) * 10 + type_name(s) * 100 + type_name(1.5) * 1000;
}
void log_two(int a) { LOG("value %d", a); }
void log_none(void) { LOG("plain"); }

/* Attributes in every position. */
__attribute__((noinline)) static int helper_ni(int x) { return x * 7 + 1; }
static inline __attribute__((always_inline)) int helper_ai(int x) { return x ^ 0x55; }
__attribute__((weak)) int weak_default(int x) { return x + 1; }
__attribute__((used, section(".keep"))) static const uint32_t magic_word = 0xfeedc0deu;
int __attribute__((pure)) attr_calls(int x) { return helper_ni(x) + helper_ai(x); }
uint32_t read_magic(void) { return magic_word; }
static int unused_fn(int x) __attribute__((unused));
static int unused_fn(int x) { return x; }

_Alignas(8) static uint8_t aligned_buf[16];
struct __attribute__((aligned(8))) aligned_s {
    uint8_t b;
};
unsigned align_info(void) { return _Alignof(struct aligned_s) * 100 + sizeof(struct aligned_s) * 10 + (_Alignof(max_align_t) >= 8); }
uint8_t *aligned_ptr(void) { return aligned_buf; }

/* Enums: explicit values, negative values, use in arithmetic, sizeof. */
enum color { RED = 1, GREEN = 2, BLUE = 4, WHITE = RED | GREEN | BLUE };
enum level { LOW = -1, MID = 0, HIGH = 1 };
enum wide { WIDE_A = 0x12345 };
typedef enum __attribute__((packed)) { TINY_A, TINY_B } tiny_t;
unsigned enum_sizes(void) { return sizeof(enum color) * 1000 + sizeof(enum level) * 100 + sizeof(enum wide) * 10 + sizeof(tiny_t); }
int enum_math(enum color c, enum level l) { return (c & WHITE) * (int)l; }
struct with_enum {
    enum color c;
    uint8_t after;
};
unsigned enum_field_offset(void) { return offsetof(struct with_enum, after); }
uint8_t enum_field_read(const struct with_enum *w) { return w->c == BLUE ? w->after : 0; }

/* Character and string literal forms. */
unsigned char_consts(void) { return '\n' + '\x41' + '\101' + '\\' + '\'' + '\0' + L'z' + (unsigned char)'\xff'; }
unsigned multi_char(void) { return sizeof(L"ab") * 100 + sizeof("a" "bc") * 10 + sizeof(u8"x"); }
const char *concat_str(void) { return "abc" "def" "\0hidden"; }
char file_initial(void) { return __FILE__[0] != 0; }
int line_no(void) { return __LINE__; }
#line 500
int line_no_set(void) { return __LINE__; }

/* Control-flow corners. */
int duff_sum(const uint8_t *p, unsigned n) {
    int s = 0;
    n &= 7;
    switch (n) {
    case 7: s += *p++; /* fall through */
    case 6: s += *p++; /* fall through */
    case 5: s += *p++; /* fall through */
    case 4: s += *p++; /* fall through */
    case 3: s += *p++; /* fall through */
    case 2: s += *p++; /* fall through */
    case 1: s += *p++; /* fall through */
    case 0:
        break;
    }
    return s;
}

int goto_into_block(int x) {
    int r = 0;
    if (x > 10)
        goto inside;
    if (x > 0) {
        r = 1;
    inside:
        r += x;
    }
    return r;
}

int goto_retry(int x) {
    int tries = 0;
again:
    if (tries < 2 && ext_sink(x + tries) < 0) {
        tries++;
        goto again;
    }
    return tries;
}

int switch_default_first(int x) {
    switch (x) {
    default:
        return -1;
    case 1:
    case 2:
        return 10;
    case 3: {
        int y = x * 2;
        return y;
    }
    }
}

int comma_and_ternary(int a, int b) {
    int r = (a++, b += a, a + b);
    r += a > b ? (a -= 1, a) : (b -= 1, b);
    return r;
}

int cond_omitted(int a, int b) { return a ?: b; }
int nested_ternary_lvalue(int *p, int *q, int sel) { return *(sel ? p : q) += 1; }
int logical_chain(int a, int b, int c) { return (a && b) || (!a && c) ? 1 : 0; }
int shifts_mixed(int8_t a, uint8_t b, int16_t c) { return (a << 2) + (b >> 1) + (c >> 3) + (a >> 1); }
unsigned promote_mix(uint8_t a, int8_t b, uint16_t c) { return c - (a < b) + (uint8_t)(a + 200) + (int8_t)(b * 3); }
long long widen(int a, unsigned b) { return (long long)a + b + (a < 0 ? -1LL : 1LL); }
_Bool to_bool(int x) { return x; }
int bool_arith(_Bool a, _Bool b) { return a + b + (a && !b); }

/* K&R definition and an unprototyped declaration. */
int knr_add(a, b)
int a;
short b;
{ return a + b; }

/* Arrays of arrays, pointers to arrays, array parameters with qualifiers. */
static const uint8_t font[3][5] = {{1, 2, 3, 4, 5}, {6, 7, 8, 9, 10}, {11, 12, 13, 14, 15}};
uint8_t font_at(unsigned ch, unsigned row) { return font[ch % 3][row % 5]; }
unsigned row_sum(const uint8_t (*row)[5]) { return (*row)[0] + (*row)[4]; }
unsigned font_row_sum(unsigned ch) { return row_sum(&font[ch % 3]); }
int arr_param(int a[static 2], const int b[const restrict 2]) { return a[0] + b[1]; }
size_t ptr_diff(const int *a, const int *b) { return (size_t)(a - b); }

/* Function pointer typedefs and returning function pointers. */
typedef int (*binop_t)(int, int);
static int op_add(int a, int b) { return a + b; }
static int op_sub(int a, int b) { return a - b; }
binop_t pick_op(int sub) { return sub ? op_sub : op_add; }
int (*pick_op2(int sub))(int, int) { return sub ? op_sub : op_add; }
int apply_op(int sub, int a, int b) { return pick_op(sub)(a, b); }

/* Static locals and a local extern. */
unsigned next_id(void) {
    static unsigned counter = 100;
    return ++counter;
}
int uses_local_extern(int x) {
    extern int ext_sink(int);
    return ext_sink(x) + 1;
}

/* Variadic definitions: the variable arguments are read through va_list. */
int sum_ints(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int s = 0;
    n &= 3;
    for (int i = 0; i < n; i++)
        s += va_arg(ap, int);
    va_end(ap);
    return s;
}
unsigned pick_arg(unsigned which, unsigned a, ...) {
    va_list ap, aq;
    va_start(ap, a);
    unsigned b = va_arg(ap, unsigned);
    va_copy(aq, ap);
    unsigned c = va_arg(aq, unsigned);
    va_end(aq);
    va_end(ap);
    return which == 0 ? a : which == 1 ? b : c;
}
int call_variadic(int a, int b) { return sum_ints(2, a, b); }

/* A logging front end: the va_list goes to the formatter, the result to the console. */
extern int vsnprintf(char *buf, size_t n, const char *fmt, va_list ap);
extern void console_write(const char *s, size_t n);
static char log_buf[64];
static unsigned log_level_min = 2;
__attribute__((format(printf, 2, 3))) int log_msg(unsigned level, const char *fmt, ...) {
    if (level < log_level_min)
        return 0;
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(log_buf, sizeof log_buf, fmt, ap);
    va_end(ap);
    if (n < 0)
        return n;
    if ((unsigned)n >= sizeof log_buf)
        n = sizeof log_buf - 1;
    console_write(log_buf, (size_t)n);
    return n;
}
int log_reading(int sensor, long long ts) { return log_msg(3, "%d@%lld", sensor, ts); }

/* 64-bit variable arguments start at an even argument word. */
uint64_t sum_u64(unsigned n, ...) {
    va_list ap;
    va_start(ap, n);
    uint64_t s = 0;
    if (n & 1)
        s += va_arg(ap, uint64_t);
    if (n & 2)
        s += va_arg(ap, uint64_t);
    va_end(ap);
    return s;
}
