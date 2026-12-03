/* Two functions the compiler finds to be the same code, of which one then calls the other
 * (GCC at -Os). */
typedef int (*fn_t)(int);
fn_t cb;
fn_t tab[4];

int through(int x) { return (*cb)(x); }
int through_again(int x) {
#if MUTANT == 1
    return (*tab[0])(x);
#else
    return (**cb)(x);
#endif
}
