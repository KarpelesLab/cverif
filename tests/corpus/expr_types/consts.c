/* The type of a constant (C11 6.4.4.1p5, 6.4.4.4p11).  With WRONG, what each function
   returns where its constant has the type cverif used to give it: `int` or `unsigned int`
   by the value alone, and `int` for a character constant with a prefix. */
#define T(e) \
    _Generic((e), int: 1, unsigned: 2, long: 3, unsigned long: 4, long long: 5, unsigned long long: 6, \
             unsigned short: 7, default: 0)
#ifdef WRONG
int suffix_l(void) { return 1; }
int suffix_ul(void) { return 2; }
int hex_l(void) { return 2; }
int wide(void) { return 0; }
int c16(void) { return 4; }
int c32(void) { return 0; }
#else
int suffix_l(void) { return T(1L); }
int suffix_ul(void) { return T(1UL); }
int hex_l(void) { return T(0x80000000L); }
int wide(void) { return L'\xffffffff' > 0; }
int c16(void) { return sizeof(u'a'); }
int c32(void) { return U'\xffffffff' > 0; }
#endif

/* The same before and after: a decimal constant that no `int` holds is a `long long`, a
   hexadecimal one an `unsigned int`; a `char16_t` promotes to `int`; `wchar_t` is
   `unsigned int`. */
int decimal(void) { return T(2147483648) * 10 + T(0x80000000); }
int c16_minus(void) { return -u'a' < 0; }
int wide_t(void) { return T(L'a'); }

/* The compiler's own: `char32_t` is `unsigned long` to GCC and `unsigned int` to clang, and
   a decimal constant above LLONG_MAX a `long long` to GCC, an `unsigned long long` to
   clang. */
int c32_t(void) { return T(U'a'); }
int above(void) { return 18446744073709551615 > 0; }

int main(void) { return 0; }
