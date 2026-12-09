/* Callers of the memcpy of rust_memcpy.S (#135): compiler_builtins' routine behind a weak
 * wrapper tail-jumping to it. */
typedef unsigned int size_t;
void *memcpy(void *restrict d, const void *restrict s, size_t n);

void copy(char *restrict d, const char *restrict s, size_t n) { memcpy(d, s, n); }

void _start(void) { for (;;); }
