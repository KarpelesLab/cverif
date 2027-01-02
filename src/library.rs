//! What the routines of the C library and of the compiler's run-time library do, written as C.
//!
//! A call to one of these routines is not compared like a call to a function of the program:
//! the compiler knows what `memcpy` or a division helper does and both sides are held to that
//! meaning (see `verify::model_runtime_call`, `verify::model_mem_call` and the library calls
//! of `c::exec`).  A result that rests on such a call therefore rests on the code the image has
//! under that name doing what the name promises.  That is checked here, for the routines this
//! file can state: each is verified, like any function against its source, against the plain
//! C text below, and gets a verdict of its own that its callers are listed as resting on
//! (`FuncReport::modulo`).
//!
//! The texts say what the routine returns and stores for every argument the caller may pass:
//! what C leaves undefined (a zero divisor, overlapping blocks for `memcpy`, a shift by the
//! width or more) is left undefined here in the same way, so nothing is required of the code
//! there, as nothing is at a call site.
//!
//! Three kinds of text:
//!
//! * `Exact`: the routine's result is fully specified, and a difference is a difference.
//! * `Sign`: only the sign of the result is specified (`strcmp`, `memcmp`); the text returns
//!   one permitted value, so a proof is a proof but a difference in the returned value proves
//!   nothing and is not reported as one.
//! * A routine with no text here (soft-float arithmetic and some conversions, whose IEEE rounding
//!   the model of `fp` keeps as functions it knows nothing of, 64-bit division) is not
//!   verified: the results that rest on its meaning are not PROVED (see
//!   `verify::unproved_library`), and it is listed among what they rest on.

/// How much of a routine's behaviour its text pins down.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum Kind {
    Exact,
    Sign,
}

/// One routine: its names, what it is called in reports, and its C text with `NAME` for the
/// function's name.
#[non_exhaustive]
pub struct Spec {
    pub names: &'static [&'static str],
    pub what: &'static str,
    pub kind: Kind,
    pub text: &'static str,
}

const PRELUDE: &str = "typedef unsigned int u32; typedef unsigned long long u64; typedef long long s64;\n\
typedef unsigned char u8; typedef unsigned int size_t;\n";

pub const SPECS: &[Spec] = &[
    Spec {
        names: &["__aeabi_uidiv", "__udivsi3"],
        what: "unsigned 32-bit division",
        kind: Kind::Exact,
        text: "u32 NAME(u32 n, u32 d) { return n / d; }",
    },
    Spec {
        names: &["__aeabi_idiv", "__divsi3"],
        what: "signed 32-bit division",
        kind: Kind::Exact,
        text: "int NAME(int n, int d) { return n / d; }",
    },
    Spec {
        names: &["__aeabi_uidivmod"],
        what: "unsigned 32-bit division with remainder",
        kind: Kind::Exact,
        text: "u64 NAME(u32 n, u32 d) { return ((u64)(n % d) << 32) | (n / d); }",
    },
    Spec {
        names: &["__aeabi_idivmod"],
        what: "signed 32-bit division with remainder",
        kind: Kind::Exact,
        text: "u64 NAME(int n, int d) { return ((u64)(u32)(n % d) << 32) | (u32)(n / d); }",
    },
    Spec {
        names: &["__umodsi3"],
        what: "unsigned 32-bit remainder",
        kind: Kind::Exact,
        text: "u32 NAME(u32 n, u32 d) { return n % d; }",
    },
    Spec {
        names: &["__modsi3"],
        what: "signed 32-bit remainder",
        kind: Kind::Exact,
        text: "int NAME(int n, int d) { return n % d; }",
    },
    Spec {
        names: &["__aeabi_lmul", "__muldi3"],
        what: "64-bit multiplication",
        kind: Kind::Exact,
        text: "u64 NAME(u64 a, u64 b) { return a * b; }",
    },
    Spec {
        names: &["__aeabi_llsl", "__ashldi3"],
        what: "64-bit shift left",
        kind: Kind::Exact,
        text: "u64 NAME(u64 a, int n) { return a << n; }",
    },
    Spec {
        names: &["__aeabi_llsr", "__lshrdi3"],
        what: "64-bit logical shift right",
        kind: Kind::Exact,
        text: "u64 NAME(u64 a, int n) { return a >> n; }",
    },
    Spec {
        names: &["__aeabi_lasr", "__ashrdi3"],
        what: "64-bit arithmetic shift right",
        kind: Kind::Exact,
        text: "s64 NAME(s64 a, int n) { return a >> n; }",
    },
    Spec {
        names: &["__aeabi_lcmp"],
        what: "signed 64-bit comparison",
        kind: Kind::Exact,
        text: "int NAME(s64 a, s64 b) { return a < b ? -1 : a > b; }",
    },
    Spec {
        names: &["__aeabi_ulcmp"],
        what: "unsigned 64-bit comparison",
        kind: Kind::Exact,
        text: "int NAME(u64 a, u64 b) { return a < b ? -1 : a > b; }",
    },
    Spec {
        names: &["__clzsi2"],
        what: "count of leading zeros",
        kind: Kind::Exact,
        text: "int NAME(u32 x) { return __builtin_clz(x); }",
    },
    Spec {
        names: &["__popcountsi2"],
        what: "population count",
        kind: Kind::Exact,
        text: "int NAME(u32 x) { return __builtin_popcount(x); }",
    },
    Spec {
        names: &["__ctzsi2"],
        what: "count of trailing zeros",
        kind: Kind::Exact,
        text: "int NAME(u32 x) { return __builtin_ctz(x); }",
    },
    // libgcc's bit-counting routines (GCC's manual, "Bit operations" of the run-time library),
    // which GCC calls for the built-ins of these names on a core without an instruction for
    // them.  Each text is the built-in itself, whose meaning the model gives (`c::exec`:
    // `popcount`, `parity`, `ffs`, `clz`, `ctz`, `clrsb`) and which is the meaning
    // `verify::model_runtime_call` gives a call of the routine: so a routine proved against
    // its text returns, for every argument it is defined for, what its callers were compared
    // with.  (All but the leading and trailing zeros are defined for every argument, zero
    // included: `ffs` of zero is zero, `clrsb` of zero and of minus one the width less one;
    // a count of zeros of zero is undefined for the routine as for its callers.  The 32-bit
    // population count is above.)
    Spec {
        names: &["__popcountdi2"],
        what: "64-bit population count",
        kind: Kind::Exact,
        text: "int NAME(u64 x) { return __builtin_popcountll(x); }",
    },
    Spec {
        names: &["__paritysi2"],
        what: "parity",
        kind: Kind::Exact,
        text: "int NAME(u32 x) { return __builtin_parity(x); }",
    },
    Spec {
        names: &["__paritydi2"],
        what: "64-bit parity",
        kind: Kind::Exact,
        text: "int NAME(u64 x) { return __builtin_parityll(x); }",
    },
    Spec {
        names: &["__ffssi2"],
        what: "find first set",
        kind: Kind::Exact,
        text: "int NAME(int x) { return __builtin_ffs(x); }",
    },
    Spec {
        names: &["__ffsdi2"],
        what: "64-bit find first set",
        kind: Kind::Exact,
        text: "int NAME(s64 x) { return __builtin_ffsll(x); }",
    },
    // (Undefined for zero, as the built-ins are: so is a call of the routine, see
    // `verify::model_runtime_call`.)
    Spec {
        names: &["__clzdi2"],
        what: "64-bit count of leading zeros",
        kind: Kind::Exact,
        text: "int NAME(u64 x) { return __builtin_clzll(x); }",
    },
    Spec {
        names: &["__ctzdi2"],
        what: "64-bit count of trailing zeros",
        kind: Kind::Exact,
        text: "int NAME(u64 x) { return __builtin_ctzll(x); }",
    },
    Spec {
        names: &["__clrsbsi2"],
        what: "count of leading redundant sign bits",
        kind: Kind::Exact,
        text: "int NAME(int x) { return __builtin_clrsb(x); }",
    },
    Spec {
        names: &["__clrsbdi2"],
        what: "64-bit count of leading redundant sign bits",
        kind: Kind::Exact,
        text: "int NAME(s64 x) { return __builtin_clrsbll(x); }",
    },
    // RTABI conversion helpers use core registers even on a hard-float
    // image. Return the IEEE bits as integer words so the contract has the
    // base calling convention. The solver expands the casts in fp::conversion_bits.
    Spec {
        names: &["__aeabi_i2f", "__floatsisf"],
        what: "signed 32-bit integer to single precision",
        kind: Kind::Exact,
        text: "u32 NAME(int x) { union { float f; u32 u; } r; r.f = (float)x; return r.u; }",
    },
    Spec {
        names: &["__aeabi_ui2f", "__floatunsisf"],
        what: "unsigned 32-bit integer to single precision",
        kind: Kind::Exact,
        text: "u32 NAME(u32 x) { union { float f; u32 u; } r; r.f = (float)x; return r.u; }",
    },
    Spec {
        names: &["__aeabi_i2d", "__floatsidf"],
        what: "signed 32-bit integer to double precision",
        kind: Kind::Exact,
        text: "u64 NAME(int x) { union { double f; u64 u; } r; r.f = (double)x; return r.u; }",
    },
    Spec {
        names: &["__aeabi_ui2d", "__floatunsidf"],
        what: "unsigned 32-bit integer to double precision",
        kind: Kind::Exact,
        text: "u64 NAME(u32 x) { union { double f; u64 u; } r; r.f = (double)x; return r.u; }",
    },
    Spec {
        names: &["__aeabi_l2f", "__floatdisf"],
        what: "signed 64-bit integer to single precision",
        kind: Kind::Exact,
        text: "u32 NAME(s64 x) { union { float f; u32 u; } r; r.f = (float)x; return r.u; }",
    },
    Spec {
        names: &["__aeabi_ul2f", "__floatundisf"],
        what: "unsigned 64-bit integer to single precision",
        kind: Kind::Exact,
        text: "u32 NAME(u64 x) { union { float f; u32 u; } r; r.f = (float)x; return r.u; }",
    },
    Spec {
        names: &["__aeabi_l2d", "__floatdidf"],
        what: "signed 64-bit integer to double precision",
        kind: Kind::Exact,
        text: "u64 NAME(s64 x) { union { double f; u64 u; } r; r.f = (double)x; return r.u; }",
    },
    Spec {
        names: &["__aeabi_ul2d", "__floatundidf"],
        what: "unsigned 64-bit integer to double precision",
        kind: Kind::Exact,
        text: "u64 NAME(u64 x) { union { double f; u64 u; } r; r.f = (double)x; return r.u; }",
    },
    Spec {
        names: WIDEN,
        what: "single to double precision",
        kind: Kind::Exact,
        text: "u64 NAME(u32 x) { union { u32 u; float f; } a; union { double d; u64 u; } b; \
               a.u = x; b.d = (double)a.f; return b.u; }",
    },
    // The run-time ABI's floating-point comparisons (RTABI 4.1.2): 1 where the relation
    // holds, 0 where it does not or an operand is a NaN (1 for `cmpun` exactly where one is).
    // The texts are C's comparisons, which are bit-exact for every input (see `fp`).
    Spec {
        names: &["__aeabi_fcmpeq"],
        what: "single-precision comparison (==)",
        kind: Kind::Exact,
        text: "int NAME(float a, float b) { return a == b; }",
    },
    Spec {
        names: &["__aeabi_fcmplt"],
        what: "single-precision comparison (<)",
        kind: Kind::Exact,
        text: "int NAME(float a, float b) { return a < b; }",
    },
    Spec {
        names: &["__aeabi_fcmple"],
        what: "single-precision comparison (<=)",
        kind: Kind::Exact,
        text: "int NAME(float a, float b) { return a <= b; }",
    },
    Spec {
        names: &["__aeabi_fcmpge"],
        what: "single-precision comparison (>=)",
        kind: Kind::Exact,
        text: "int NAME(float a, float b) { return a >= b; }",
    },
    Spec {
        names: &["__aeabi_fcmpgt"],
        what: "single-precision comparison (>)",
        kind: Kind::Exact,
        text: "int NAME(float a, float b) { return a > b; }",
    },
    Spec {
        names: &["__aeabi_fcmpun"],
        what: "single-precision comparison (unordered)",
        kind: Kind::Exact,
        text: "int NAME(float a, float b) { return a != a || b != b; }",
    },
    Spec {
        names: &["__aeabi_dcmpeq"],
        what: "double-precision comparison (==)",
        kind: Kind::Exact,
        text: "int NAME(double a, double b) { return a == b; }",
    },
    Spec {
        names: &["__aeabi_dcmplt"],
        what: "double-precision comparison (<)",
        kind: Kind::Exact,
        text: "int NAME(double a, double b) { return a < b; }",
    },
    Spec {
        names: &["__aeabi_dcmple"],
        what: "double-precision comparison (<=)",
        kind: Kind::Exact,
        text: "int NAME(double a, double b) { return a <= b; }",
    },
    Spec {
        names: &["__aeabi_dcmpge"],
        what: "double-precision comparison (>=)",
        kind: Kind::Exact,
        text: "int NAME(double a, double b) { return a >= b; }",
    },
    Spec {
        names: &["__aeabi_dcmpgt"],
        what: "double-precision comparison (>)",
        kind: Kind::Exact,
        text: "int NAME(double a, double b) { return a > b; }",
    },
    Spec {
        names: &["__aeabi_dcmpun"],
        what: "double-precision comparison (unordered)",
        kind: Kind::Exact,
        text: "int NAME(double a, double b) { return a != a || b != b; }",
    },
    // `fabs`, `fmax`, `fmin` and their `float` and `long double` forms (C11 7.12.7.2,
    // 7.12.12.2, 7.12.12.3, with F.10.4.2, F.10.9.2 and F.10.9.3).  The text is the built-in,
    // read as what C11 says the library's function returns and no more (`fp::c11_fabs`,
    // `fp::c11_max_min`, `c::exec::C11::Contract`): the absolute value of a number; the
    // larger (the smaller) of two numbers, either of two that compare equal (the two zeros:
    // the standard asks for neither); the number where the other argument is a quiet NaN;
    // a quiet NaN where the standard says "a NaN" (two NaNs, `fabs` of one); anything for a
    // signalling NaN, whose behaviour the standard does not define (F.2.1).  The value the
    // code returns decides what is left open (`verify::c11_result`); a call of the routine
    // is given the same meaning, with an unknown for the routine's choice at that call
    // (`verify::model_c11_call`).  (`long double` has the format of `double`: AAPCS32.)
    Spec {
        names: &["fabsf"],
        what: "fabsf (C11 7.12.7.2)",
        kind: Kind::Exact,
        text: "float NAME(float x) { return __builtin_fabsf(x); }",
    },
    Spec {
        names: &["fabs"],
        what: "fabs (C11 7.12.7.2)",
        kind: Kind::Exact,
        text: "double NAME(double x) { return __builtin_fabs(x); }",
    },
    Spec {
        names: &["fabsl"],
        what: "fabsl (C11 7.12.7.2)",
        kind: Kind::Exact,
        text: "long double NAME(long double x) { return __builtin_fabsl(x); }",
    },
    Spec {
        names: &["fmaxf"],
        what: "fmaxf (C11 7.12.12.2)",
        kind: Kind::Exact,
        text: "float NAME(float x, float y) { return __builtin_fmaxf(x, y); }",
    },
    Spec {
        names: &["fmax"],
        what: "fmax (C11 7.12.12.2)",
        kind: Kind::Exact,
        text: "double NAME(double x, double y) { return __builtin_fmax(x, y); }",
    },
    Spec {
        names: &["fmaxl"],
        what: "fmaxl (C11 7.12.12.2)",
        kind: Kind::Exact,
        text: "long double NAME(long double x, long double y) { return __builtin_fmaxl(x, y); }",
    },
    Spec {
        names: &["fminf"],
        what: "fminf (C11 7.12.12.3)",
        kind: Kind::Exact,
        text: "float NAME(float x, float y) { return __builtin_fminf(x, y); }",
    },
    Spec {
        names: &["fmin"],
        what: "fmin (C11 7.12.12.3)",
        kind: Kind::Exact,
        text: "double NAME(double x, double y) { return __builtin_fmin(x, y); }",
    },
    Spec {
        names: &["fminl"],
        what: "fminl (C11 7.12.12.3)",
        kind: Kind::Exact,
        text: "long double NAME(long double x, long double y) { return __builtin_fminl(x, y); }",
    },
    // `abs`, `labs`, `llabs`, `imaxabs` (C11 7.22.6.1, 7.8.2.1): the absolute value, undefined
    // where it cannot be represented (the most negative value), as here.  A freestanding
    // compiler calls them (#88), where a hosted one computes the value in place of the call.
    Spec {
        names: &["abs"],
        what: "abs",
        kind: Kind::Exact,
        text: "int NAME(int x) { return x < 0 ? -x : x; }",
    },
    Spec {
        names: &["labs"],
        what: "labs",
        kind: Kind::Exact,
        text: "long NAME(long x) { return x < 0 ? -x : x; }",
    },
    Spec {
        names: &["llabs", "imaxabs"],
        what: "llabs",
        kind: Kind::Exact,
        text: "s64 NAME(s64 x) { return x < 0 ? -x : x; }",
    },
    Spec {
        names: &["memset"],
        what: "memset",
        kind: Kind::Exact,
        text: "void *NAME(void *d, int c, size_t n) { u8 *p = d; for (size_t i = 0; i != n; i++) p[i] = (u8)c; return d; }",
    },
    Spec {
        names: &["__aeabi_memset", "__aeabi_memset4", "__aeabi_memset8"],
        what: "memset (run-time ABI argument order)",
        kind: Kind::Exact,
        text: "void NAME(void *d, size_t n, int c) { u8 *p = d; for (size_t i = 0; i != n; i++) p[i] = (u8)c; }",
    },
    Spec {
        names: &["__aeabi_memclr", "__aeabi_memclr4", "__aeabi_memclr8"],
        what: "clearing memory",
        kind: Kind::Exact,
        text: "void NAME(void *d, size_t n) { u8 *p = d; for (size_t i = 0; i != n; i++) p[i] = 0; }",
    },
    // `bzero` (POSIX.1-2001, removed in 2008) and `explicit_bzero` (BSD, glibc 2.25, newlib):
    // `n` zero bytes at `d`; the second only differs in that the compiler may not leave out a
    // call of it, which says nothing of what the code does.
    Spec {
        names: &["bzero", "explicit_bzero"],
        what: "clearing memory (bzero)",
        kind: Kind::Exact,
        text: "void NAME(void *d, size_t n) { u8 *p = d; for (size_t i = 0; i != n; i++) p[i] = 0; }",
    },
    Spec {
        names: &["memcpy"],
        what: "memcpy",
        kind: Kind::Exact,
        text: "void *NAME(void *restrict d, const void *restrict s, size_t n) { u8 *p = d; const u8 *q = s; \
               for (size_t i = 0; i != n; i++) p[i] = q[i]; return d; }",
    },
    Spec {
        names: &["__aeabi_memcpy", "__aeabi_memcpy4", "__aeabi_memcpy8"],
        what: "memcpy (run-time ABI)",
        kind: Kind::Exact,
        text: "void NAME(void *restrict d, const void *restrict s, size_t n) { u8 *p = d; const u8 *q = s; \
               for (size_t i = 0; i != n; i++) p[i] = q[i]; }",
    },
    Spec {
        names: &["memmove"],
        what: "memmove",
        kind: Kind::Exact,
        text: "void *NAME(void *d, const void *s, size_t n) { u8 *p = d; const u8 *q = s; \
               if ((u32)p - (u32)q >= n) { for (size_t i = 0; i != n; i++) p[i] = q[i]; } \
               else { while (n) { n--; p[n] = q[n]; } } return d; }",
    },
    Spec {
        names: &["__aeabi_memmove", "__aeabi_memmove4", "__aeabi_memmove8"],
        what: "memmove (run-time ABI)",
        kind: Kind::Exact,
        text: "void NAME(void *d, const void *s, size_t n) { u8 *p = d; const u8 *q = s; \
               if ((u32)p - (u32)q >= n) { for (size_t i = 0; i != n; i++) p[i] = q[i]; } \
               else { while (n) { n--; p[n] = q[n]; } } }",
    },
    Spec {
        names: &["strlen"],
        what: "strlen",
        kind: Kind::Exact,
        text: "size_t NAME(const char *s) { size_t n = 0; while (s[n]) n++; return n; }",
    },
    Spec {
        names: &["strcpy"],
        what: "strcpy",
        kind: Kind::Exact,
        text: "char *NAME(char *restrict d, const char *restrict s) { size_t i = 0; \
               for (;;) { char c = s[i]; d[i] = c; if (!c) break; i++; } return d; }",
    },
    Spec {
        names: &["strncpy"],
        what: "strncpy",
        kind: Kind::Exact,
        text: "char *NAME(char *restrict d, const char *restrict s, size_t n) { size_t i = 0; \
               for (; i != n && s[i]; i++) d[i] = s[i]; for (; i != n; i++) d[i] = 0; return d; }",
    },
    Spec {
        names: &["strcat"],
        what: "strcat",
        kind: Kind::Exact,
        text: "char *NAME(char *restrict d, const char *restrict s) { size_t i = 0, j = 0; while (d[i]) i++; \
               for (;;) { char c = s[j]; d[i + j] = c; if (!c) break; j++; } return d; }",
    },
    Spec {
        names: &["strncat"],
        what: "strncat",
        kind: Kind::Exact,
        text: "char *NAME(char *restrict d, const char *restrict s, size_t n) { size_t i = 0, j = 0; \
               while (d[i]) i++; for (; j != n && s[j]; j++) d[i + j] = s[j]; d[i + j] = 0; return d; }",
    },
    Spec {
        names: &["strchr"],
        what: "strchr",
        kind: Kind::Exact,
        text: "char *NAME(const char *s, int c) { for (;; s++) { if (*s == (char)c) return (char *)s; \
               if (!*s) return 0; } }",
    },
    Spec {
        names: &["strrchr"],
        what: "strrchr",
        kind: Kind::Exact,
        text: "char *NAME(const char *s, int c) { const char *r = 0; for (;; s++) { if (*s == (char)c) r = s; \
               if (!*s) return (char *)r; } }",
    },
    Spec {
        names: &["strnlen"],
        what: "strnlen",
        kind: Kind::Exact,
        text: "size_t NAME(const char *s, size_t n) { size_t i = 0; while (i != n && s[i]) i++; return i; }",
    },
    Spec {
        names: &["memchr"],
        what: "memchr",
        kind: Kind::Exact,
        text: "void *NAME(const void *s, int c, size_t n) { const u8 *p = s; \
               for (; n; n--, p++) if (*p == (u8)c) return (void *)p; return 0; }",
    },
    Spec {
        names: &["strcmp"],
        what: "strcmp",
        kind: Kind::Sign,
        text: "int NAME(const char *a, const char *b) { for (;; a++, b++) { u8 x = *a, y = *b; \
               if (x != y || !x) return x - y; } }",
    },
    Spec {
        names: &["strncmp"],
        what: "strncmp",
        kind: Kind::Sign,
        text: "int NAME(const char *a, const char *b, size_t n) { for (; n; n--, a++, b++) { u8 x = *a, y = *b; \
               if (x != y || !x) return x - y; } return 0; }",
    },
    Spec {
        names: &["memcmp"],
        what: "memcmp",
        kind: Kind::Sign,
        text: "int NAME(const void *a, const void *b, size_t n) { const u8 *p = a, *q = b; \
               for (; n; n--, p++, q++) if (*p != *q) return *p - *q; return 0; }",
    },
];

/// Compiler runtime shifts of a 64-bit value in r1:r0 by the count in r2.
pub(crate) fn wide_shift(name: &str) -> bool {
    matches!(
        name,
        "__aeabi_llsl" | "__aeabi_llsr" | "__aeabi_lasr" | "__ashldi3" | "__lshrdi3" | "__ashrdi3"
    )
}

pub(crate) const WIDEN: &[&str] = &["__aeabi_f2d", "__extendsfdf2"];

/// Some widening routines preserve the signalling bit. Retry the same
/// bitwise contract excluding exactly signalling NaNs. The caller must
/// prove the exclusion for every call (verify::unproved_library).
pub(crate) fn nonsignaling_widen(name: &str) -> Option<String> {
    if !WIDEN.contains(&name) {
        return None;
    }
    let text = source(name)?;
    Some(text.replacen(
        "{",
        "{ if ((x & 0x7fc00000u) == 0x7f800000u && (x & 0x003fffffu)) __builtin_unreachable();",
        1,
    ))
}

/// Why the time `name` takes depends on the bytes behind its argument `arg` (by position),
/// whatever its code is, for the routines whose meaning makes it so: what they return says
/// how far they read, and they may read no further (a search, a string's length, a
/// comparison that C defines up to the first difference or the terminator, a copy up to
/// the terminator).  In words that follow the routine's name.  None for another routine or
/// another argument, and for `memcmp`, which may read both blocks whole: nothing is known
/// of its time without its code.
pub(crate) fn reads_until(name: &str, arg: usize) -> Option<&'static str> {
    let (args, why): (&[usize], _) = match name {
        "strlen" | "strchr" | "strrchr" => (&[0], "reads the string up to its terminator"),
        "strcpy" => (&[1], "reads the string up to its terminator"),
        "strcat" => (&[0, 1], "reads the string up to its terminator"),
        "strnlen" => (&[0], "reads the string up to its terminator or its length"),
        "strncpy" => (&[1], "reads the string up to its terminator or its length"),
        "strncat" => (&[0, 1], "reads the string up to its terminator or its length"),
        "strcmp" => (
            &[0, 1],
            "reads the strings up to their first difference or the terminator",
        ),
        "strncmp" => (
            &[0, 1],
            "reads the strings up to their first difference, the terminator or its length",
        ),
        "memchr" => (&[0], "reads the block up to the first byte that matches"),
        _ => return None,
    };
    args.contains(&arg).then_some(why)
}

/// Is `name` an integer division routine of the compiler's run-time library?  The time of
/// one made of shifts and subtractions depends on its operands, and so does a divide
/// instruction's on the cores that have one (see `ct::Timing`).
pub(crate) fn divides(name: &str) -> bool {
    matches!(
        name,
        "__aeabi_uidiv"
            | "__aeabi_idiv"
            | "__aeabi_uidivmod"
            | "__aeabi_idivmod"
            | "__aeabi_uldivmod"
            | "__aeabi_ldivmod"
            | "__udivsi3"
            | "__divsi3"
            | "__umodsi3"
            | "__modsi3"
            | "__udivdi3"
            | "__divdi3"
            | "__umoddi3"
            | "__moddi3"
            | "__udivmoddi4"
            | "__divmoddi4"
    )
}

/// The text of a routine by one of its names.
pub fn spec(name: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.names.contains(&name))
}

/// A translation unit defining `name` as its text says.
pub fn source(name: &str) -> Option<String> {
    let s = spec(name)?;
    Some(format!("{PRELUDE}{}\n", s.text.replace("NAME", name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_parses() {
        let opts = crate::c::Options::default();
        for s in SPECS {
            for n in s.names {
                let src = source(n).unwrap();
                let prog = crate::c::parse_text("<library>", &src, &opts).unwrap_or_else(|e| panic!("{n}: {e}"));
                assert!(prog.funcs.iter().any(|f| *f.name == **n && f.body.is_some()), "{n}");
            }
        }
    }

    #[test]
    fn names_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for s in SPECS {
            for n in s.names {
                assert!(seen.insert(*n), "{n} twice");
            }
        }
    }
}
