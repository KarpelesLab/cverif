/* The type of the result of a built-in is its prototype's.  With WRONG, what each function
   returns with the type cverif used to give it: `int` for `labs` and the overflow
   predicates, `unsigned int` for `bswap32`, `float` for `__builtin_inf()`. */
#ifdef WRONG
int labs_t(long x) { (void)x; return 2; }
int bswap_t(unsigned x) { (void)x; return 2; }
int inf_size(void) { return 4; }
int overflow_t(int a, int b) { (void)a; (void)b; return 2; }
#else
int labs_t(long x) { return _Generic(__builtin_labs(x), long: 1, int: 2); }
int bswap_t(unsigned x) { return _Generic(__builtin_bswap32(x), unsigned long: 1, unsigned: 2); }
int inf_size(void) { return sizeof(__builtin_inf()); }
int overflow_t(int a, int b)
{
    int r;
    return _Generic(__builtin_add_overflow(a, b, &r), _Bool: 1, int: 2);
}
#endif

int main(void) { return 0; }
