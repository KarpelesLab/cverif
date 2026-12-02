/* Constructs cverif does not model.  Only the function that uses one may be reported as
 * unsupported; everything around it must still be verified. */
#include <stdarg.h>
#include <stdint.h>

unsigned before_unsupported(unsigned x) { return x ^ 0x55; }

/* Two variable bounds (one is modelled, see vla.c). */
int vla_sum(unsigned n) {
    n = (n & 3) + 1;
    int buf[n][n];
    for (unsigned i = 0; i < n; i++)
        buf[i][0] = (int)i;
    return buf[n - 1][0];
}

/* An ordinary instruction is executed for the source (see asm_inline.c); one that uses the
 * stack pointer is not. */
unsigned asm_nop(unsigned x) {
    __asm__ volatile("mov r3, r3" : : : "r3");
    return x;
}
unsigned asm_sp(void) {
    unsigned x;
    __asm__ volatile("mov %0, sp" : "=r"(x));
    return x;
}
unsigned asm_after(unsigned x) { return x + 1; }

int computed_goto(unsigned i) {
    static void *const labels[] = {&&l0, &&l1};
    goto *labels[i & 1];
l0:
    return 10;
l1:
    return 20;
}

int stmt_expr_loop(int n) {
    return ({ int s = 0; for (int i = 0; i < (n & 3); i++) s += i; s; });
}

void *use_alloca(unsigned n) { return __builtin_alloca_with_align(n, 256); }

/* Calls a function that is unsupported: this one is unsupported too, and says why. */
int calls_vla(unsigned n) { return vla_sum(n) + 1; }

int after_unsupported(int x) { return x * 3; }
