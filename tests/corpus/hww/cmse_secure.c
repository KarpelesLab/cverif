/* A secure image's entry points (Trezor's secure monitor): built with -mcmse and linked
 * with --cmse-implib, which puts a secure gateway (sg; b.w __acle_se_NAME) for each in
 * .gnu.sgstubs and writes an import library of their addresses for the non-secure side. */
int __attribute__((cmse_nonsecure_entry)) smcall_invoke(int a, int b) { return a * 3 + b; }
int __attribute__((cmse_nonsecure_entry)) other_entry(int a) { return a + 7; }
void _start(void) { for (;;); }
