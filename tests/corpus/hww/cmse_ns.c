/* The non-secure image (Trezor's kernel) calls the secure gateways of another image through
 * the import library: from far away, through the linker's long-branch veneers
 * (__smcall_invoke_veneer: ldr.w pc, [pc]; .word the gateway's address). */
int smcall_invoke(int a, int b);
int other_entry(int a);
int invoke0(int x) { return smcall_invoke(x, 0) + 1; }
int invoke2(int x, int y) { return smcall_invoke(y, x); }
int other(int x) { return other_entry(x) * 2; }
void _start(void) { for (;;); }
