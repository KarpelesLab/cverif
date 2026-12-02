/* Constructs cverif does not model.  Only the function that uses one may be reported as
 * unsupported; everything around it must still be verified. */
#include <stdarg.h>
#include <stdint.h>

unsigned before_unsupported(unsigned x) { return x ^ 0x55; }

int vla_sum(unsigned n) {
    n = (n & 3) + 1;
    int buf[n];
    for (unsigned i = 0; i < n; i++)
        buf[i] = (int)i;
    return buf[n - 1];
}

void asm_nop(void) { __asm__ volatile("nop"); }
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

void *use_alloca(unsigned n) { return __builtin_alloca(n); }

/* Calls a function that is unsupported: this one is unsupported too, and says why. */
int calls_vla(unsigned n) { return vla_sum(n) + 1; }

int after_unsupported(int x) { return x * 3; }
