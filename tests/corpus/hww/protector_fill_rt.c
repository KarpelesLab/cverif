/* What protector_fill.c calls, without source in the proofs: the C library's memset (and the run-time ABI's __aeabi_memclr), the
 * stack protector's failure handler (one that never returns, or, with HANDLER_RETURNS, one
 * that does), and the guard as an object of the program (with GUARD_IN_C; otherwise the
 * linker places it, as KeepKey's linker script does). */
#include <stddef.h>
#include <stdint.h>

void *memset(void *d, int c, size_t n)
{
    unsigned char *p = d;
    while (n--)
        *p++ = (unsigned char)c;
    return d;
}

/* What clang calls for memset(d, 0, n). */
void __aeabi_memclr(void *d, size_t n)
{
    memset(d, 0, n);
}

#ifdef HANDLER_RETURNS
void __stack_chk_fail(void)
{
}
#else
void __stack_chk_fail(void)
{
    for (;;)
        ;
}
#endif

#ifdef GUARD_IN_C
uintptr_t __stack_chk_guard;
#endif

void _start(void)
{
    for (;;)
        ;
}
