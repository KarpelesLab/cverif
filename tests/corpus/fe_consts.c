/* Constant-evaluation conformance: every function returns a compile-time constant.  A
 * compiler folds it into the object code; cverif evaluates it from the source.  They must
 * agree, with and without -fshort-enums. */
#include <stddef.h>
#include <stdint.h>

/* --- sizes and alignments of the basic types --- */
unsigned sz_basic(void) {
    return sizeof(char) + sizeof(short) * 10 + sizeof(int) * 100 + sizeof(long) * 1000 + sizeof(long long) * 10000 +
           sizeof(void *) * 100000 + sizeof(_Bool) * 1000000;
}
unsigned sz_float(void) { return sizeof(float) + sizeof(double) * 10 + sizeof(long double) * 100; }
unsigned al_basic(void) {
    return _Alignof(char) + _Alignof(short) * 10 + _Alignof(int) * 100 + _Alignof(long long) * 1000 +
           _Alignof(double) * 10000 + _Alignof(void *) * 100000;
}
unsigned sz_typedefs(void) {
    return sizeof(size_t) + sizeof(ptrdiff_t) * 10 + sizeof(wchar_t) * 100 + sizeof(intmax_t) * 1000 +
           sizeof(uintptr_t) * 10000 + sizeof(int_fast8_t) * 100000 + sizeof(int_least16_t) * 1000000;
}
unsigned sz_max_align(void) { return sizeof(max_align_t) * 10 + _Alignof(max_align_t); }

/* --- structure layout --- */
struct s_pad { char a; int b; char c; };
struct s_ll { char a; long long b; };
struct s_nested { char a; struct s_pad p; short s; };
struct s_arr { short a[3]; char b; };
struct s_flex { int n; char data[]; };
struct s_packed { char a; int b; short c; } __attribute__((packed));
struct s_packed_ll { char a; long long b; } __attribute__((packed));
struct s_aligned { char a; } __attribute__((aligned(8)));
struct s_member_aligned { char a; int b __attribute__((aligned(8))); char c; };
struct s_alignas { char a; _Alignas(4) char b; };
union u_mix { char a; short b; long long c; char d[9]; };
struct s_empty_arr { int n; int zero[0]; };
struct s_fnptr { void (*f)(void); char c; };
unsigned lay_sizes(void) {
    return sizeof(struct s_pad) + sizeof(struct s_ll) * 100 + sizeof(struct s_nested) * 10000 + sizeof(struct s_arr) * 1000000;
}
unsigned lay_sizes2(void) {
    return sizeof(struct s_flex) + sizeof(struct s_packed) * 10 + sizeof(struct s_packed_ll) * 100 +
           sizeof(struct s_aligned) * 10000 + sizeof(union u_mix) * 100000;
}
unsigned lay_sizes3(void) {
    return sizeof(struct s_member_aligned) + sizeof(struct s_alignas) * 100 + sizeof(struct s_empty_arr) * 1000 +
           sizeof(struct s_fnptr) * 10000;
}
unsigned lay_aligns(void) {
    return _Alignof(struct s_pad) + _Alignof(struct s_ll) * 10 + _Alignof(struct s_packed) * 100 +
           _Alignof(struct s_aligned) * 1000 + _Alignof(union u_mix) * 10000 + _Alignof(struct s_member_aligned) * 100000;
}
unsigned lay_offsets(void) {
    return offsetof(struct s_pad, b) + offsetof(struct s_pad, c) * 10 + offsetof(struct s_ll, b) * 100 +
           offsetof(struct s_nested, p.c) * 1000 + offsetof(struct s_nested, s) * 100000;
}
unsigned lay_offsets2(void) {
    return offsetof(struct s_packed, b) + offsetof(struct s_packed, c) * 10 + offsetof(struct s_arr, a[2]) * 100 +
           offsetof(struct s_flex, data) * 1000 + offsetof(struct s_member_aligned, b) * 10000 +
           offsetof(struct s_member_aligned, c) * 100000;
}

/* --- bit-fields --- */
struct bf_a { unsigned a : 3; unsigned b : 5; unsigned c : 9; };
struct bf_b { unsigned char a : 3; unsigned short b : 9; unsigned c : 20; };
struct bf_c { unsigned a : 1; unsigned : 0; unsigned b : 1; };
struct bf_d { char x; unsigned a : 4; char y; };
struct bf_e { long long a : 40; unsigned b : 8; };
struct bf_f { unsigned short a : 12; unsigned short b : 12; };
struct bf_p { unsigned a : 3; unsigned b : 30; } __attribute__((packed));
unsigned bf_sizes(void) {
    return sizeof(struct bf_a) + sizeof(struct bf_b) * 10 + sizeof(struct bf_c) * 100 + sizeof(struct bf_d) * 1000 +
           sizeof(struct bf_e) * 10000 + sizeof(struct bf_f) * 1000000 + sizeof(struct bf_p) * 10000000;
}
unsigned bf_offsets(void) { return offsetof(struct bf_d, y) + _Alignof(struct bf_d) * 10 + _Alignof(struct bf_e) * 100; }

/* --- enumerations: the size depends on -fshort-enums --- */
enum e_small { ES_A, ES_B, ES_C };
enum e_neg { EN_A = -1, EN_B = 1 };
enum e_byte { EB_MAX = 255 };
enum e_word { EW_MAX = 256 };
enum e_sword { ESW_MIN = -129 };
enum e_big { EBG = 0x10000 };
enum e_huge { EH = 0x80000000u };
enum e_packed { EP_A, EP_B } __attribute__((packed));
struct s_enum { enum e_small e; char c; enum e_word w; };
unsigned en_sizes(void) {
    return sizeof(enum e_small) + sizeof(enum e_neg) * 10 + sizeof(enum e_byte) * 100 + sizeof(enum e_word) * 1000 +
           sizeof(enum e_sword) * 10000 + sizeof(enum e_big) * 100000 + sizeof(enum e_huge) * 1000000;
}
unsigned en_packed(void) { return sizeof(enum e_packed) + sizeof(struct s_enum) * 10 + offsetof(struct s_enum, w) * 1000; }
unsigned en_consts(void) { return sizeof(ES_A) + sizeof(EB_MAX) * 10 + sizeof(EH) * 100; }
/* Signedness of the enumerated type itself. */
int en_sign_small(void) { return (enum e_small)-1 < 0; }
int en_sign_neg(void) { return (enum e_neg)-1 < 0; }
int en_sign_byte(void) { return (enum e_byte)-1 < 0; }

/* --- integer promotions and the usual arithmetic conversions --- */
unsigned pr_sizes(void) {
    char c = 0; short s = 0; long long ll = 0; unsigned char uc = 0;
    return sizeof(c + c) + sizeof(s + s) * 10 + sizeof(c + ll) * 100 + sizeof(+uc) * 1000 + sizeof(~s) * 10000 +
           sizeof(c ? s : c) * 100000 + sizeof(1 ? c : ll) * 1000000 + sizeof(uc << 1) * 10000000;
}
int pr_signs(void) {
    return (-1 < 0u) + ((unsigned char)255 > -1) * 10 + ((unsigned short)65535 > -1) * 100 + (-1 < 0ul) * 1000 +
           (-1 < 0ll) * 10000 + (-1 < (unsigned char)1) * 100000 + (-1ll < 0u) * 1000000;
}
int pr_char(void) { return ((char)0xff > 0) + ((signed char)0xff < 0) * 10 + ('\xff' > 0) * 100 + ((char)-1 == 255) * 1000; }
unsigned pr_lit(void) {
    return sizeof(1) + sizeof(1u) * 10 + sizeof(1l) * 100 + sizeof(1ll) * 1000 + sizeof(2147483647) * 10000 +
           sizeof(2147483648) * 100000 + sizeof(0x80000000) * 1000000 + sizeof(0xffffffff) * 10000000;
}
unsigned pr_lit2(void) {
    return sizeof(0x100000000) + sizeof(4294967295) * 10 + sizeof(4294967295u) * 100 + sizeof('a') * 1000 +
           sizeof(L'a') * 10000 + sizeof(1.0f) * 100000 + sizeof(1.0) * 1000000;
}
int pr_lit_sign(void) { return (0x80000000 > 0) + (2147483648 > 0) * 10 + (-0x80000000 > 0) * 100 + (0xffffffff > 0) * 1000; }
int pr_bool(void) { return (_Bool)2 + (_Bool)0.5 * 10 + (_Bool)(void *)0 * 100 + sizeof((_Bool)1 + (_Bool)1) * 1000; }
int pr_bitfield(void) {
    struct { unsigned a : 3; int b : 3; unsigned long long c : 3; } x = {7, -1, 7};
    return (x.a - 8 < 0) + (x.b < 0) * 10 + sizeof(x.a + 0) * 100 + (x.a << 29 < 0) * 1000;
}

/* --- arithmetic folded at compile time --- */
int ar_div(void) { return (-7 / 2) * 1000 + (-7 % 2) * 100 + (7 / -2) * 10 + (7 % -2); }
int ar_shift(void) { return (-16 >> 2) + (1 << 30 >> 29) * 100 + (int)(0x80000000u >> 31) * 1000 + ((-1) >> 31) * 10000; }
unsigned ar_wrap(void) { return (0u - 1) / 0x10000000 + (unsigned char)(200 + 100) * 100 + (unsigned short)(-1) % 1000 * 1000; }
int ar_narrow(void) { return (signed char)200 + (short)40000 * 1 + (int)(unsigned char)-1 * 100000; }
long long ar_ll(void) { return 0x7fffffffLL * 3 + (1LL << 40) + (-1LL >> 63) + (long long)(unsigned)-1; }
unsigned long long ar_ull(void) { return ~0ull / 3 + (1ull << 63 >> 60); }
int ar_cmp(void) { return (1 < 2) + (2 <= 2) * 10 + (3 == 3.0) * 100 + (!5) * 1000 + (!!5) * 10000 + (1 && 0 || 1) * 100000; }
int ar_cond(void) { return (1 ? 2 : 3) + (0 ? 2 : 3) * 10 + (sizeof(int) == 4 ? 7 : 9) * 100; }
int ar_comma(void) { return (1, 2, 3); }
int ar_float_conv(void) { return (int)3.99 + (int)-3.99 * 10 + (int)(2.5f * 4) * 1000 + (int)(1e3) * 10000; }

/* --- character and string constants --- */
unsigned ch_consts(void) { return 'a' + '\n' * 1000 + '\0' + '\x41' * 100000 + '\101' * 10000000; }
unsigned ch_multi(void) { return 'ab'; }
unsigned ch_escape(void) { return '\a' + '\b' * 10 + '\f' * 100 + '\r' * 1000 + '\t' * 10000 + '\v' * 100000 + '\\' * 1000000; }
unsigned ch_wide(void) { return L'\x1234' + (unsigned)(L'a' - 'a'); }
unsigned st_sizes(void) { return sizeof("") + sizeof("abc") * 10 + sizeof("a" "b" "c") * 100 + sizeof("\0\0") * 1000 + sizeof("\x41\101") * 10000; }
unsigned st_wide(void) { return sizeof(L"ab") + sizeof(u"ab") * 100 + sizeof(U"ab") * 10000 + sizeof(u8"ab") * 1000000; }
unsigned st_index(void) { return "hello"[1] + "\xff"[0] * 1000 + L"xyz"[2] * 1000000; }

/* --- arrays, pointers, compound literals --- */
int g_arr[] = {1, 2, 3, 4, 5};
char g_str[] = "hello";
int g_2d[][3] = {{1, 2, 3}, {4, 5, 6}};
int g_desig[] = {[2] = 5, [7] = 1};
struct s_pad g_structs[] = {{1, 2, 3}, {4, 5, 6}, {7, 8, 9}};
unsigned arr_sizes(void) {
    return sizeof(g_arr) / sizeof(g_arr[0]) + sizeof(g_str) * 10 + sizeof(g_2d) * 100 + sizeof(g_2d[0]) * 10000 +
           sizeof(g_desig) / sizeof(int) * 1000000;
}
unsigned arr_sizes2(void) { return sizeof(g_structs) + sizeof((int[]){1, 2, 3}) * 1000 + sizeof(int[3][4]) * 100000; }
unsigned ptr_sizes(void) {
    return sizeof(&g_arr) + sizeof(*g_arr) * 10 + sizeof(&g_arr[1] - &g_arr[0]) * 100 + sizeof(int (*)[10]) * 1000 +
           sizeof(void (*)(void)) * 10000 + sizeof(*(char (*)[7])0) * 100000;
}
int ptr_diff(void) { return (int)(&g_arr[4] - &g_arr[1]) + (int)((char *)&g_arr[2] - (char *)g_arr) * 10; }
unsigned vla_free_sizeof(void) { int n = 3; (void)n; return sizeof(int[sizeof(short) * 4]); }

/* --- _Static_assert and __builtin_offsetof in constant contexts --- */
_Static_assert(sizeof(struct s_pad) == 12, "layout");
_Static_assert(offsetof(struct s_ll, b) == 8, "long long alignment");
enum { OFF_C = offsetof(struct s_pad, c), N_ARR = sizeof(g_arr) / sizeof(*g_arr) };
char g_sized[OFF_C + N_ARR];
unsigned const_ctx(void) { return sizeof(g_sized) + OFF_C * 100; }
