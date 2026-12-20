/* A fixed initializer and a variable-length array cleared by the compiler
 * before the caller wipes it again (#205). */
unsigned __stack_chk_guard = 12345;
__attribute__((noreturn, no_stack_protector)) void __stack_chk_fail(void) { for (;;); }
void _start(void) { for (;;); }

void explicit_bzero(void *, unsigned);
__attribute__((noinline)) void memzero(void *p, unsigned n) { explicit_bzero(p, n); }

unsigned wipe_vla(unsigned n) {
    unsigned char fallback[4] = {0};
    unsigned char tmp[n];
#ifdef SHORT_WIPE
    memzero(tmp, n - 1);
#else
    memzero(tmp, n);
#endif
    if (n == 1) return tmp[0];
    if (n == 4) return tmp[3];
    return fallback[0];
}
