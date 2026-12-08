/* Issue #106: __builtin_add_overflow is a macro of cverif's own model, not of the source. */
#if !defined(__has_builtin)
#define __has_builtin(X) 0
#endif
#if __has_builtin(__builtin_add_overflow)
int f(unsigned a, unsigned b) { unsigned r; return __builtin_add_overflow(a, b, &r); }
#else
int f(unsigned a, unsigned b) { return a + b < a; }
#endif
