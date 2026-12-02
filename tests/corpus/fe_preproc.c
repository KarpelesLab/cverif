/* Preprocessor conformance: every function returns a value that depends on a preprocessor
 * feature, so a compiler's object code and cverif's reading of the source must agree.
 * Build with -Itests/corpus/fe_inc_a -Itests/corpus/fe_inc_b -include tests/corpus/fe_forced.h
 * -DFE_DROP=1 -UFE_DROP -DFE_KEEP=5. */
#pragma GCC diagnostic ignored "-Wunused-function"
#include <fe_chain.h>
#include <stdint.h>

unsigned chain(void) { return FE_CHAIN_FIRST * 100 + FE_CHAIN_SECOND; }
unsigned forced(void) { return FE_FORCED; }

#ifdef FE_DROP
unsigned undefined_on_cmdline(void) { return 1; }
#else
unsigned undefined_on_cmdline(void) { return 2 + FE_KEEP; }
#endif

#if __has_include(<stdint.h>) && !__has_include("no_such_header_anywhere.h")
#define HAS_INC 1
#else
#define HAS_INC 0
#endif
#if defined(__has_include) && __has_include(<fe_chain.h>)
#define HAS_INC2 1
#else
#define HAS_INC2 0
#endif
unsigned has_include(void) { return HAS_INC * 10 + HAS_INC2; }

/* __COUNTER__ counts expansions; the three uses below are 0, 1 and 2. */
enum { C0 = __COUNTER__, C1 = __COUNTER__, C2 = __COUNTER__ };
unsigned counter(void) { return C0 * 100 + C1 * 10 + C2; }

/* Variadic macros: plain, GNU comma swallowing, named, __VA_OPT__, counting. */
#define SUM3(a, ...) sum3(a, __VA_ARGS__)
#define OPT(a, ...) sum3(a, 0 __VA_OPT__(+ 1), 0 __VA_OPT__(+ __VA_ARGS__))
#define GNU(fmt, ...) sum3(fmt, 1, ##__VA_ARGS__)
#define NAMED(first, rest...) sum3(first, rest)
#define NARGS_(a, b, c, d, n, ...) n
#define NARGS(...) NARGS_(__VA_ARGS__, 4, 3, 2, 1, 0)
static inline unsigned sum3(unsigned a, unsigned b, unsigned c) { return a * 100 + b * 10 + c; }
static inline unsigned sum2as3(unsigned a, unsigned b) { return a * 100 + b * 10 + 9; }
#define sum3_2(a, b) sum2as3(a, b)
unsigned va_plain(unsigned x) { return SUM3(x, 2, 3); }
unsigned va_opt_some(unsigned x) { return OPT(x, 7); }
unsigned va_opt_none(unsigned x) { return OPT(x); }
unsigned va_gnu_some(unsigned x) { return GNU(x, 4); }
unsigned va_named(unsigned x) { return NAMED(x, 5, 6); }
unsigned va_count(void) { return NARGS(a) * 100 + NARGS(a, b, c) * 10 + NARGS(a, b, c, d); }

/* Stringification and pasting. */
#define STR_(x) #x
#define STR(x) STR_(x)
#define CAT_(a, b) a##b
#define CAT(a, b) CAT_(a, b)
#define VERSION 12
unsigned stringify(void) { return sizeof(STR(VERSION)) * 100 + sizeof(STR_(VERSION)) * 10 + (STR(a  +  b)[2] == '+'); }
unsigned paste(void) {
    unsigned CAT(val, VERSION) = 40;
    return val12 + CAT(0x, 10) + CAT(1, 0);
}

/* Self-reference and rescanning. */
#define SELF (SELF_VALUE + 1)
#define SELF_VALUE 4
#define F(x) G(x)
#define F1(x) F(x) EMPTY
#define G(x) (x * 2)
#define EMPTY
unsigned rescan(void) { return SELF + F(3) + F1(1); }

/* #if arithmetic. */
#if (1 << 4) == 16 && -1 < 0 && (2 > 1 ? 3 : 4) == 3 && 'A' == 65 && !defined(NOPE) && (0x10 | 010) == 24
#define IF_OK 1
#else
#define IF_OK 0
#endif
#if -1 > 0u
#define IF_UNSIGNED 1
#else
#define IF_UNSIGNED 0
#endif
#if 0
#error not reached
#elif UNDEFINED_NAME
#error not reached either
#else
#define IF_ELSE 1
#endif
unsigned if_arith(void) { return IF_OK * 100 + IF_UNSIGNED * 10 + IF_ELSE; }

/* Digraphs, _Pragma, #line, null directive. */
#
_Pragma("GCC diagnostic ignored \"-Wunused-variable\"")
unsigned digraphs(unsigned i) <%
    unsigned a<:4:> = <%1, 2, 3, 4%>;
    return a<:i & 3:>;
%>
unsigned line_before(void) { return __LINE__; }
#line 5000
unsigned line_after(void) { return __LINE__; }
#line 300 "renamed.c"
unsigned line_renamed(void) { return __LINE__ * 10 + (__FILE__[0] == 'r'); }

/* Predefined macros the corpus relies on. */
unsigned predefined(void) {
    return (__STDC__ == 1) + (sizeof(__func__) == 11) * 10 + (__CHAR_BIT__ == 8) * 100 +
           (__BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__) * 1000;
}
