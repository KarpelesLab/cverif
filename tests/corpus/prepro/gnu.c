/* Code that chooses an implementation by compiler: GCC and clang take the first branch. */
#ifdef __GNUC__
#define HALF(x) ((x) >> 1)
#else
#define HALF(x) ((x) / 3)
#endif

unsigned half(unsigned x) { return HALF(x); }

#if defined(__clang__) || defined(__GNUC__)
int gnu(void) { return 1; }
#else
int gnu(void) { return 0; }
#endif

#if __GNUC__ >= 4
int four(void) { return 4; }
#else
int four(void) { return 3; }
#endif
